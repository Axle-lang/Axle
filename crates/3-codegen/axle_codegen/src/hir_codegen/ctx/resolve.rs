//! Function / method resolution helpers on `ProgramCodegen`.
//!
//! Centralises the `mcg.functions[id.0 as usize]` lookup so call
//! sites stop duplicating the bounds-checked pattern. Method
//! resolution chains through the same path so the `may_throw` skip
//! optimisation works uniformly on both `HirCallTarget::Function`
//! and `HirCallTarget::Method`.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::slot::{LocalSlot, ParamSlot};
use crate::labels;
use axle_codegen_kernel::expect_ptr;
use axle_hir::{LocalId, ParamId};
use inkwell::types::StructType;
use inkwell::values::{IntValue, PointerValue};

/// The coroutine frame is `async_lowering`'s sole parameter, minted as
/// `ParamId(0)` (`FRAME_PARAM`); the resume signature is `i64 resume(frame*)`.
const ASYNC_FRAME_PARAM: ParamId = ParamId::new(0);

/// Contextual-hint strings for [`ProgramCodegen::resolve_local`] /
/// [`ProgramCodegen::resolve_param`]. These flow into
/// `msg::local_not_bound(ctx, …)` / `msg::param_not_bound(ctx, …)` so
/// a sema bug that ships an unbound id still points at the offending
/// lowering pass. Centralised here so every spelling is enforced in
/// one place — adding a new caller picks an existing constant or
/// declares a new one beside its peers.
pub(crate) mod ctx_hint {
    pub const ADDR_OF: &str = "addr_of";
    pub const LVALUE: &str = "lvalue";
    pub const THIS: &str = "this";
    pub const INDEX_RECEIVER: &str = "index receiver";
    pub const LOAD: &str = "load";
    pub const SUPER_CALL_SELF: &str = "super_call_self";
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Borrow the `HirFunction` currently being emitted, or `None`
    /// outside an active `emit_body` frame (and for an out-of-range
    /// `current_fn_id`, which fuzz / hand-built-HIR fixtures can ship).
    ///
    /// Single source of truth for the two-step
    /// `current_fn_id` → `hir.functions[fid.0]` walk: every consumer of a
    /// sema stamp on the enclosing function (`is_program_entry`,
    /// `async_frame`, `effective_return_type`, the locals / params tables)
    /// reads it through here, so the bounds-checked pattern exists once and
    /// the "which function am I in" question has one answer.
    ///
    /// The borrow is `&'hir`, straight off `hir.functions` — never a copy of
    /// a stamped field, so the CONV-004 no-mirror contract holds.
    pub(in crate::hir_codegen) fn current_fn(&self) -> Option<&'hir axle_hir::HirFunction> {
        let fid = self.state.bindings.current_fn_id?;
        self.hir.functions.get(fid.0 as usize)
    }

    /// Borrow the `HirTypeDef` for `id`, or `None` if the id is out
    /// of range. Single source of truth for the
    /// `cg.hir.types.get(id.0 as usize).map(|(_, d)| d)` pattern.
    pub(in crate::hir_codegen) fn type_def(
        &self,
        id: axle_hir::TypeId,
    ) -> Option<&'hir axle_hir::HirTypeDef> {
        self.hir.types.get(id.0 as usize).map(|(_, d)| d)
    }

    /// Borrow the aggregate definition for `id` when the type id refers
    /// to a heap aggregate — a `HirTypeDef::Class` or the distinct
    /// `HirTypeDef::Exception` circuit, which shares the class carrier's
    /// field / method / base shape (so field GEP, heap alloc, and dtor
    /// lowering treat it identically). Returns `None` for structs, enums,
    /// traits, aliases — or an out-of-range id.
    pub(in crate::hir_codegen) fn class_def(
        &self,
        id: axle_hir::TypeId,
    ) -> Option<&'hir axle_hir::HirTypeDef> {
        match self.type_def(id) {
            Some(
                def @ (axle_hir::HirTypeDef::Class { .. } | axle_hir::HirTypeDef::Exception { .. }),
            ) => Some(def),
            _ => None,
        }
    }

    /// Build the ABI-layout oracle from this module's pinned datalayout
    /// (`lib::pin_module_layout`). Single source of truth for the
    /// `TargetData::create(module.get_data_layout())` plumbing — the
    /// low-level LLVM mechanism lives in the codegen kernel
    /// ([`AbiLayout`]), so lowerers query concrete `align N` /
    /// `dereferenceable(N)` / allocation sizes without hand-rolling
    /// `TargetData` at each site.
    pub(in crate::hir_codegen) fn abi_layout(&self) -> axle_codegen_kernel::AbiLayout {
        let dl = self.mcg.module.get_data_layout();
        axle_codegen_kernel::AbiLayout::from_data_layout(&dl.as_str().to_string_lossy())
    }

    /// `sizeof(st)` as an `i64` **literal**, for the allocators that take a
    /// byte count.
    ///
    /// inkwell's `StructType::size_of()` answers with a constant
    /// *expression* — `ptrtoint (ptr getelementptr (%T, ptr null, i32 1) to
    /// i64)` — which is a correct value and a poor operand. It survives
    /// verbatim wherever no constant-folding pass runs (the `-O0` pipeline is
    /// canonicalization only), and, worse, it answers `None` to
    /// `get_zero_extended_constant()`, so every consumer that gates on a
    /// known count silently declines: `emit_libc_malloc`'s
    /// `dereferenceable_or_null(N)` is attached for an array allocation and
    /// dropped for a struct one, purely because of how the same number was
    /// spelled. [`AbiLayout::abi_size`] is `getTypeAllocSize`, exactly what
    /// that expression evaluates to, so this is a change of spelling and not
    /// of value.
    ///
    /// `size_of()` still runs, as the *sizedness* check: it is the one thing
    /// it answers that the layout oracle does not, and querying the size of
    /// an opaque type is not a question `TargetData` may be asked.
    pub(in crate::hir_codegen) fn struct_alloc_size_i64(
        &self,
        st: StructType<'ctx>,
    ) -> Result<IntValue<'ctx>, CodegenError> {
        if st.size_of().is_none() {
            return Err(internal_err(msg::runtime_alloc_size_unknown(st)));
        }
        let bytes = self.abi_layout().abi_size(&st);
        Ok(self.context.i64_type().const_int(bytes, false))
    }

    /// [`Self::struct_alloc_size_i64`] for any sized value type — an array's
    /// element storage type, a coroutine frame — where the size is a *factor*
    /// of the byte count rather than the whole of it.
    ///
    /// A symbolic operand costs the same there as it does alone: a runtime
    /// `count * sizeof(elem)` is a genuine `mul` either way, but with a
    /// constant-expression factor the product answers `None` to
    /// `get_zero_extended_constant()`, so the overflow check and the
    /// `dereferenceable_or_null` that read it both decline for a composite
    /// element and attach for a scalar one — a difference in the element type,
    /// not in what is known about the allocation.
    pub(in crate::hir_codegen) fn value_alloc_size_i64(
        &self,
        ty: inkwell::types::BasicTypeEnum<'ctx>,
    ) -> Option<IntValue<'ctx>> {
        // `size_of()` is the sizedness question; the oracle answers the value.
        inkwell::types::BasicType::size_of(&ty)?;
        let bytes = self.abi_layout().abi_size(&ty);
        Some(self.context.i64_type().const_int(bytes, false))
    }

    /// Resolve the LLVM struct layout registered for `id` during
    /// `decl_types` Phase 1, or fail with `struct_layout_missing`.
    /// Every user `TypeId` is registered before any lowering reads its
    /// layout, so a miss is a sema/codegen drift, never a user error.
    pub(in crate::hir_codegen) fn resolve_struct_type(
        &self,
        id: axle_hir::TypeId,
    ) -> Result<inkwell::types::StructType<'ctx>, CodegenError> {
        self.mcg
            .type_mapper
            .user_type(id.0)
            .ok_or_else(|| internal_err(msg::struct_layout_missing(id)))
    }

    /// Resolve the current async resume machine's frame — its LLVM struct
    /// layout and the live frame pointer (`ParamId(0)`) — for a lowerer
    /// that must address a frame field synthesised outside the HIR body
    /// (the catch-binding store). Fails when the enclosing function carries
    /// no `async_frame`, which is a sema/codegen drift, not a user error.
    pub(in crate::hir_codegen) fn current_async_frame(
        &mut self,
    ) -> Result<(StructType<'ctx>, PointerValue<'ctx>), CodegenError> {
        let frame_tid = self
            .current_fn()
            .and_then(|f| f.async_frame)
            .ok_or_else(|| internal_err(msg::CATCH_FRAME_FIELD_OUTSIDE_ASYNC))?;
        let frame_ty = self.resolve_struct_type(frame_tid)?;
        let ptr_ty = self.opaque_ptr_type();
        let raw = self
            .resolve_param(ASYNC_FRAME_PARAM, ctx_hint::LOAD)?
            .read(self.ir(), ptr_ty.into(), labels::LL_CORO_FRAME_PTR)?;
        let frame_ptr = expect_ptr(raw, "async frame parameter is a pointer")?;
        Ok((frame_ty, frame_ptr))
    }

    /// Resolve a top-level `FunctionId` to its LLVM `FunctionValue`.
    /// Single source of truth so call-sites can stop duplicating the
    /// bounds-checked `self.mcg.functions.get(id.0 as usize).copied()`
    /// pattern.
    pub(in crate::hir_codegen) fn resolve_function(
        &self,
        id: axle_hir::FunctionId,
    ) -> Result<inkwell::values::FunctionValue<'ctx>, CodegenError> {
        self.mcg
            .functions
            .get(id.0 as usize)
            .copied()
            .ok_or_else(|| internal_err(msg::function_not_registered(id)))
    }

    /// Resolve `(class TypeId, MethodId)` to its LLVM `FunctionValue`
    /// by reading the class's method list via `TypeIndices.class_defs`
    /// — O(1).
    pub(in crate::hir_codegen) fn resolve_method(
        &self,
        class: axle_hir::TypeId,
        method: axle_hir::MethodId,
    ) -> Result<inkwell::values::FunctionValue<'ctx>, CodegenError> {
        self.resolve_method_with_id(class, method).map(|(v, _)| v)
    }

    /// Same as [`Self::resolve_method`] but also surfaces the
    /// underlying `FunctionId`. Lets call-site lowering pass it to
    /// `lower_llvm_call` so the `may_throw` skip-check optimisation
    /// works on method dispatch.
    pub(in crate::hir_codegen) fn resolve_method_with_id(
        &self,
        class: axle_hir::TypeId,
        method: axle_hir::MethodId,
    ) -> Result<(inkwell::values::FunctionValue<'ctx>, axle_hir::FunctionId), CodegenError> {
        let def = self
            .indices
            .class_defs
            .get(&class)
            .copied()
            .ok_or_else(|| internal_err(msg::class_type_not_found(class)))?;
        let methods = match def {
            axle_hir::HirTypeDef::Class { methods, .. }
            | axle_hir::HirTypeDef::Exception { methods, .. }
            | axle_hir::HirTypeDef::Struct { methods, .. }
            | axle_hir::HirTypeDef::Enum { methods, .. } => methods,
            _ => return Err(internal_err(msg::type_id_not_class(class))),
        };
        let fn_id = methods
            .get(method.0 as usize)
            .copied()
            .ok_or_else(|| internal_err(msg::method_out_of_range(method, class)))?;
        let fn_val = self.resolve_function(fn_id)?;
        Ok((fn_val, fn_id))
    }

    /// Look up a local binding's [`LocalSlot`] by [`LocalId`].
    ///
    /// `ctx` is a short label (`"load"`, `"lvalue"`, `"index
    /// receiver"`, …) that surfaces in the internal-error message
    /// so a sema bug shipping an unbound `LocalId` still points at
    /// the offending lowering pass.
    pub(in crate::hir_codegen) fn resolve_local(
        &self,
        id: LocalId,
        ctx: &str,
    ) -> Result<LocalSlot<'ctx>, CodegenError> {
        self.state
            .bindings
            .locals
            .get(&id.0)
            .copied()
            .ok_or_else(|| internal_err(msg::local_not_bound(ctx, id)))
    }

    /// Look up a param binding's [`ParamSlot`] by [`ParamId`].
    /// See [`Self::resolve_local`] for the rationale.
    pub(in crate::hir_codegen) fn resolve_param(
        &self,
        id: ParamId,
        ctx: &str,
    ) -> Result<ParamSlot<'ctx>, CodegenError> {
        self.state
            .bindings
            .params
            .get(&id.0)
            .copied()
            .ok_or_else(|| internal_err(msg::param_not_bound(ctx, id)))
    }
}
