//! Function / method resolution helpers on `ProgramCodegen`.
//!
//! One bounds-checked door onto `mcg.function(id)`; method resolution goes
//! through it too, so the `may_throw` skip works the same on
//! `HirCallTarget::Function` and `HirCallTarget::Method`.

use axle_common::IntBits;
use axle_hir::{HirTypeDef, LocalId, ParamId};

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Function, Int, Pointer};
use axle_codegen_llvm_kernel::machine::AbiLayout;
use axle_codegen_llvm_kernel::types::{Repr, StructRepr};
use axle_codegen_llvm_kernel::widths::SignFill;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::slot::{LocalSlot, ParamSlot};
use crate::labels;

/// The coroutine frame is `async_lowering`'s sole parameter, minted as
/// `ParamId(0)` (`FRAME_PARAM`); the resume signature is `i64 resume(frame*)`.
const ASYNC_FRAME_PARAM: ParamId = ParamId::new(0);

/// Hints for [`ProgramCodegen::resolve_local`] / [`ProgramCodegen::resolve_param`],
/// flowing into `msg::local_not_bound` / `msg::param_not_bound` so an unbound
/// id from sema still names the offending lowering.
pub(crate) mod ctx_hint {
    pub const ADDR_OF: &str = "addr_of";
    pub const LVALUE: &str = "lvalue";
    pub const THIS: &str = "this";
    pub const INDEX_RECEIVER: &str = "index receiver";
    pub const LOAD: &str = "load";
    pub const SUPER_CALL_SELF: &str = "super_call_self";
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// The `HirFunction` being emitted, `None` outside `emit_body` and for an
    /// out-of-range `current_fn_id` (which fuzz and hand-built fixtures can
    /// ship). Every consumer of a stamp on the enclosing function reads it
    /// through here, so "which function am I in" has one answer; the `&'hir`
    /// borrow is never a copy of a stamped field.
    pub(in crate::hir_codegen) fn current_fn(&self) -> Option<&'hir axle_hir::HirFunction> {
        let fid = self.state.bindings.current_fn_id?;
        self.hir.functions.get(fid.0 as usize)
    }

    /// The FP precision contract of the function being emitted, the fast-math
    /// bundle every float lowering stamps. Read through [`Self::current_fn`],
    /// not copied onto `EmitState`: a copy is a second writer of
    /// `HirFunction::fp_mode` that drifts when a pass re-stamps. Outside a frame
    /// it is the conservative `Contract`, never the previous function's mode.
    pub(in crate::hir_codegen) fn current_fp_mode(&self) -> axle_hir::FpMode {
        self.current_fn().map(|f| f.fp_mode).unwrap_or_default()
    }

    /// The `HirTypeDef` for `id`, or `None` if the id is out of range.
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
        let def = self.type_def(id)?;
        match def {
            HirTypeDef::Class { .. } | HirTypeDef::Exception { .. } => Some(def),
            HirTypeDef::Struct { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        }
    }

    /// Build the ABI-layout oracle from this module's pinned datalayout
    /// (`module_target::pin`). The LLVM mechanism lives in the LLVM kernel
    /// ([`AbiLayout`]), so lowerers query concrete `align N` /
    /// `dereferenceable(N)` / allocation sizes without reaching for the target
    /// data at each site.
    pub(in crate::hir_codegen) fn abi_layout(&self) -> AbiLayout {
        AbiLayout::from_data_layout(&self.mcg.module.data_layout())
    }

    /// `sizeof(st)` as an `i64` **literal**, for the allocators that take a
    /// byte count.
    ///
    /// `StructRepr::size_of()` is a constant *expression* (`ptrtoint (ptr
    /// getelementptr (%T, ptr null, i32 1) to i64)`): correct, but it survives
    /// where no folding pass runs (`-O0`) and answers `None` to
    /// `Int::zero_extended`, so every consumer gating on a known count declines
    /// (`emit_libc_malloc`'s `dereferenceable_or_null(N)` attached for an array,
    /// dropped for a struct, by spelling alone). [`AbiLayout::abi_size`] is the
    /// value that expression evaluates to, in a better spelling.
    ///
    /// `size_of()` still runs as the *sizedness* check, since `TargetData` may
    /// not be asked the size of an opaque type.
    pub(in crate::hir_codegen) fn struct_alloc_size_i64(
        &self,
        st: StructRepr<'ctx>,
    ) -> Result<Int<'ctx>, CodegenError> {
        self.type_alloc_size_i64(st.into())
            .ok_or_else(|| internal_err(msg::runtime_alloc_size_unknown(st)))
    }

    /// `getTypeAllocSize(ty)` as an `i64` literal, `None` when `ty` is unsized;
    /// the primitive under [`Self::struct_alloc_size_i64`].
    ///
    /// Also the answer where the size is a *factor* of a byte count, an array's
    /// element storage type: with a constant-expression factor the product
    /// answers `None` to `Int::zero_extended`, so the overflow check and the
    /// `dereferenceable_or_null` decline for a composite element and attach for
    /// a scalar one, a difference of spelling and not of what is known.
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
            .user_type(id)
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

    /// The LLVM `Function` of a top-level `FunctionId`, read through
    /// [`super::module_cg::ModuleCg::function`], the sole door onto that table.
    pub(in crate::hir_codegen) fn resolve_function(
        &self,
        id: axle_hir::FunctionId,
    ) -> Result<Function<'ctx>, CodegenError> {
        self.mcg
            .function(id)
            .ok_or_else(|| internal_err(msg::function_not_registered(id)))
    }

    /// The LLVM `Function` of `(class TypeId, MethodId)`, found through
    /// `TypeIndices.class_defs`.
    pub(in crate::hir_codegen) fn resolve_method(
        &self,
        class: axle_hir::TypeId,
        method: axle_hir::MethodId,
    ) -> Result<Function<'ctx>, CodegenError> {
        self.resolve_method_with_id(class, method).map(|(v, _)| v)
    }

    /// [`Self::resolve_method`] plus the underlying `FunctionId`, which
    /// `lower_llvm_call` needs for the `may_throw` skip on method dispatch.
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
