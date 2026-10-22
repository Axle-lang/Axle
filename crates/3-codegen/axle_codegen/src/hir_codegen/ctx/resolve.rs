//! Function / method resolution helpers on `ProgramCodegen`.
//!
//! Centralises the `mcg.function(id)` lookup so call
//! sites stop duplicating the bounds-checked pattern. Method
//! resolution chains through the same path so the `may_throw` skip
//! optimisation works uniformly on both `HirCallTarget::Function`
//! and `HirCallTarget::Method`.

use axle_common::IntBits;
use axle_hir::{HirTypeDef, LocalId, ParamId};

use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Function, Int, Pointer};
use axle_codegen_kernel::machine::AbiLayout;
use axle_codegen_kernel::types::{Repr, StructRepr};
use axle_codegen_kernel::widths::SignFill;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::slot::{LocalSlot, ParamSlot};
use crate::labels;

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

    /// The FP precision contract of the function currently being emitted —
    /// what every `build_float_*` lowering stamps as its LLVM fast-math flag
    /// bundle.
    ///
    /// Read through [`Self::current_fn`] rather than copied onto `EmitState`:
    /// a copy is a second writer of `HirFunction::fp_mode`, and the two drift
    /// the first time a pass re-stamps the function after the seed. Outside an
    /// active frame the answer is the conservative default (`Contract`), never
    /// the previous function's mode.
    pub(in crate::hir_codegen) fn current_fp_mode(&self) -> axle_hir::FpMode {
        self.current_fn().map(|f| f.fp_mode).unwrap_or_default()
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
            Some(def @ (HirTypeDef::Class { .. } | HirTypeDef::Exception { .. })) => Some(def),
            _ => None,
        }
    }

    /// Build the ABI-layout oracle from this module's pinned datalayout
    /// (`machine::pin_to_triple`). Single source of truth for the layout
    /// plumbing — the LLVM mechanism lives in the codegen kernel
    /// ([`AbiLayout`]), so lowerers query concrete `align N` /
    /// `dereferenceable(N)` / allocation sizes without reaching for the
    /// target data at each site.
    pub(in crate::hir_codegen) fn abi_layout(&self) -> AbiLayout {
        AbiLayout::from_data_layout(&self.mcg.module.data_layout())
    }

    /// `sizeof(st)` as an `i64` **literal**, for the allocators that take a
    /// byte count.
    ///
    /// `StructRepr::size_of()` answers with a constant
    /// *expression* — `ptrtoint (ptr getelementptr (%T, ptr null, i32 1) to
    /// i64)` — which is a correct value and a poor operand. It survives
    /// verbatim wherever no constant-folding pass runs (the `-O0` pipeline is
    /// canonicalization only), and, worse, it answers `None` to
    /// `Int::zero_extended`, so every consumer that gates on a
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
        st: StructRepr<'ctx>,
    ) -> Result<Int<'ctx>, CodegenError> {
        self.type_alloc_size_i64(st.into())
            .ok_or_else(|| internal_err(msg::runtime_alloc_size_unknown(st)))
    }

    /// `getTypeAllocSize(ty)` as an `i64` literal, or `None` when `ty` is
    /// unsized. The primitive [`Self::struct_alloc_size_i64`] adds its typed
    /// error to.
    ///
    /// Also the answer where the size is a *factor* of a byte count rather
    /// than the whole of it — an array's element storage type. A symbolic
    /// operand costs the same there as it does alone: a runtime
    /// `count * sizeof(elem)` is a genuine `mul` either way, but with a
    /// constant-expression factor the product answers `None` to
    /// `Int::zero_extended`, so the overflow check and the
    /// `dereferenceable_or_null` that read it both decline for a composite
    /// element and attach for a scalar one — a difference in the element type,
    /// not in what is known about the allocation.
    pub(in crate::hir_codegen) fn type_alloc_size_i64(&self, ty: Repr<'ctx>) -> Option<Int<'ctx>> {
        // Sizedness is the type's own question; the oracle answers the value.
        if !ty.is_sized() {
            return None;
        }
        let bytes = self.abi_layout().abi_size(ty);
        Some(
            self.types()
                .int(IntBits::B64)
                .const_bits(bytes, SignFill::Zeroed),
        )
    }

    /// Resolve the LLVM struct layout registered for `id` during
    /// `decl_types` Phase 1, or fail with `struct_layout_missing`.
    /// Every user `TypeId` is registered before any lowering reads its
    /// layout, so a miss is a sema/codegen drift, never a user error.
    pub(in crate::hir_codegen) fn resolve_struct_type(
        &self,
        id: axle_hir::TypeId,
    ) -> Result<StructRepr<'ctx>, CodegenError> {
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
    ) -> Result<(StructRepr<'ctx>, Pointer<'ctx>), CodegenError> {
        let frame_tid = self
            .current_fn()
            .and_then(|f| f.async_frame)
            .ok_or_else(|| internal_err(msg::CATCH_FRAME_FIELD_OUTSIDE_ASYNC))?;
        let frame_ty = self.resolve_struct_type(frame_tid)?;
        let raw = self
            .resolve_param(ASYNC_FRAME_PARAM, ctx_hint::LOAD)?
            .read(self.ir(), labels::LL_CORO_FRAME_PTR)?;
        let frame_ptr = downcast::expect_ptr(raw, msg::ASYNC_FRAME_PARAMETER_IS_A_POINTER)?;
        Ok((frame_ty, frame_ptr))
    }

    /// Resolve a top-level `FunctionId` to its LLVM `Function`.
    /// Single source of truth so call-sites can stop duplicating the
    /// bounds-checked `mcg.functions` lookup — they read through
    /// [`super::ModuleCg::function`], the sole door onto that table.
    pub(in crate::hir_codegen) fn resolve_function(
        &self,
        id: axle_hir::FunctionId,
    ) -> Result<Function<'ctx>, CodegenError> {
        self.mcg
            .function(id)
            .ok_or_else(|| internal_err(msg::function_not_registered(id)))
    }

    /// Resolve `(class TypeId, MethodId)` to its LLVM `Function`
    /// by reading the class's method list via `TypeIndices.class_defs`
    /// — O(1).
    pub(in crate::hir_codegen) fn resolve_method(
        &self,
        class: axle_hir::TypeId,
        method: axle_hir::MethodId,
    ) -> Result<Function<'ctx>, CodegenError> {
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
    ) -> Result<(Function<'ctx>, axle_hir::FunctionId), CodegenError> {
        let def = self
            .indices
            .class_defs
            .get(&class)
            .copied()
            .ok_or_else(|| internal_err(msg::class_type_not_found(class)))?;
        let methods = match def {
            HirTypeDef::Class { methods, .. }
            | HirTypeDef::Exception { methods, .. }
            | HirTypeDef::Struct { methods, .. }
            | HirTypeDef::Enum { methods, .. } => methods,
            HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => {
                return Err(internal_err(msg::type_id_not_class(class)))
            }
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
