//! Function, method, type and binding resolution on `ProgramCodegen`.
//!
//! One bounds-checked door onto `mcg.function(id)`; method resolution goes
//! through it too, so the `may_throw` skip works the same on
//! `HirCallTarget::Function` and `HirCallTarget::Method`.

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::naming::MACHINE_FRAME_PARAM_ID;
use axle_hir_core::positions::FieldIndex;

use axle_hir::program::HirTypeDef;
use axle_hir::stmt::ReleasedStorage;

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Addr, Function, Pointer};
use axle_codegen_llvm_kernel::types::StructRepr;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::read;
use crate::slot::{LocalSlot, ParamSlot};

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
    pub const FORWARDED_READ_ONLY_ARG: &str = "forwarded_read_only_arg";
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// The `HirFunction` being emitted, `None` outside `emit_body` and for an
    /// out-of-range `current_fn_id` (which fuzz and hand-built fixtures can
    /// ship). Every consumer of a stamp on the enclosing function reads it
    /// through here, so "which function am I in" has one answer; the `&'hir`
    /// borrow is never a copy of a stamped field.
    pub(crate) fn current_fn(&self) -> Option<&'hir axle_hir::program::HirFunction> {
        let fid = self.state.bindings.current_fn_id?;
        self.hir.try_function(fid)
    }

    /// The FP precision contract of the function being emitted, the fast-math
    /// bundle every float lowering stamps. Read through [`Self::current_fn`],
    /// not copied onto `EmitState`: a copy is a second writer of
    /// `HirFunction::fp_mode` that drifts when a pass re-stamps. Outside a frame
    /// it is the conservative `Contract`, never the previous function's mode.
    pub(crate) fn current_fp_mode(&self) -> axle_hir_core::verdict::FpMode {
        self.current_fn().map(|f| f.fp_mode).unwrap_or_default()
    }

    /// The `HirTypeDef` for `id`, or `None` if the id is out of range.
    pub(crate) fn type_def(
        &self,
        id: axle_hir_core::ids::TypeId,
    ) -> Option<&'hir axle_hir::program::HirTypeDef> {
        self.hir.try_type_def(id)
    }

    /// Borrow the aggregate definition for `id` when the type id refers
    /// to a heap aggregate — a `HirTypeDef::Class` or the distinct
    /// `HirTypeDef::Exception` circuit, which shares the class carrier's
    /// field / method / base shape (so field GEP, heap alloc, and dtor
    /// lowering treat it identically). Returns `None` for structs, enums,
    /// traits, aliases — or an out-of-range id.
    pub(crate) fn class_def(
        &self,
        id: axle_hir_core::ids::TypeId,
    ) -> Option<&'hir axle_hir::program::HirTypeDef> {
        let def = self.type_def(id)?;
        match def {
            HirTypeDef::Class { .. } | HirTypeDef::Exception { .. } => Some(def),
            HirTypeDef::Struct { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        }
    }

    /// Resolve the LLVM struct layout registered for `id` during
    /// the type-declaration pass, or fail with `struct_layout_missing`.
    /// Every user `TypeId` is registered before any lowering reads its
    /// layout, so a miss is a sema/codegen drift, never a user error.
    pub(crate) fn resolve_struct_type(
        &self,
        id: axle_hir_core::ids::TypeId,
    ) -> Result<StructRepr<'ctx>, CodegenError> {
        self.mcg
            .type_mapper
            .user_type(id)
            .ok_or_else(|| internal_err(msg::struct_layout_missing(id)))
    }

    /// Resolve the current resume function's frame — its LLVM struct
    /// layout and the live frame pointer (`MACHINE_FRAME_PARAM_ID`) — for a lowerer
    /// that must address a frame field synthesised outside the HIR body
    /// (the catch-binding store). Fails when the enclosing function carries
    /// no machine frame, which is a sema/codegen drift, not a user error.
    pub(crate) fn current_machine_frame(
        &mut self,
    ) -> Result<(StructRepr<'ctx>, Pointer<'ctx>), CodegenError> {
        let frame_tid = self
            .current_fn()
            .and_then(read::function::machine_frame)
            .ok_or_else(|| internal_err(msg::CATCH_FRAME_FIELD_OUTSIDE_A_MACHINE))?;
        let frame_ty = self.resolve_struct_type(frame_tid)?;
        let raw = self
            .resolve_param(MACHINE_FRAME_PARAM_ID, ctx_hint::LOAD)?
            .read(self.ir(), labels::LL_CORO_FRAME_PTR)?;
        let frame_ptr = downcast::expect_ptr(raw, msg::MACHINE_FRAME_PARAMETER_IS_A_POINTER)?;
        Ok((frame_ty, frame_ptr))
    }

    /// The address of field `index` of the frame of the machine being resumed,
    /// for a value the HIR body names by its index and not by an expression.
    pub(crate) fn frame_field_addr(
        &mut self,
        index: FieldIndex,
    ) -> Result<Addr<'ctx>, CodegenError> {
        let (frame_ty, frame) = self.current_machine_frame()?;
        self.declared_field_addr(frame_ty, frame, index, &labels::ll_field_gep(index))
    }

    /// The address a release in place reads its value at.
    pub(crate) fn released_storage(
        &mut self,
        storage: ReleasedStorage,
    ) -> Result<Addr<'ctx>, CodegenError> {
        match storage {
            ReleasedStorage::Local(local) => self.resolve_local(local, ctx_hint::LOAD)?.as_alloca(),
            ReleasedStorage::FrameField(index) => self.frame_field_addr(index),
        }
    }

    /// The LLVM `Function` of a top-level `FunctionId`, read through
    /// [`super::module_cg::ModuleCg::function`], the sole door onto that table.
    pub(crate) fn resolve_function(
        &self,
        id: axle_hir_core::ids::FunctionId,
    ) -> Result<Function<'ctx>, CodegenError> {
        self.mcg
            .function(id)
            .ok_or_else(|| internal_err(msg::function_not_registered(id)))
    }

    /// The LLVM `Function` of `(class TypeId, MethodId)`, found through
    /// `TypeIndices.class_defs`.
    pub(crate) fn resolve_method(
        &self,
        class: axle_hir_core::ids::TypeId,
        method: axle_hir_core::ids::MethodId,
    ) -> Result<Function<'ctx>, CodegenError> {
        self.resolve_method_with_id(class, method).map(|(v, _)| v)
    }

    /// [`Self::resolve_method`] plus the underlying `FunctionId`, which
    /// `lower_llvm_call` needs for the `may_throw` skip on method dispatch.
    pub(crate) fn resolve_method_with_id(
        &self,
        class: axle_hir_core::ids::TypeId,
        method: axle_hir_core::ids::MethodId,
    ) -> Result<(Function<'ctx>, axle_hir_core::ids::FunctionId), CodegenError> {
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
            .get(method.index())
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
    pub(crate) fn resolve_local(
        &self,
        id: LocalId,
        ctx: &str,
    ) -> Result<LocalSlot<'ctx>, CodegenError> {
        self.state
            .bindings
            .locals
            .get(&id)
            .copied()
            .ok_or_else(|| internal_err(msg::local_not_bound(ctx, id)))
    }

    /// Look up a param binding's [`ParamSlot`] by [`ParamId`].
    /// See [`Self::resolve_local`] for the rationale.
    pub(crate) fn resolve_param(
        &self,
        id: ParamId,
        ctx: &str,
    ) -> Result<ParamSlot<'ctx>, CodegenError> {
        self.state
            .bindings
            .params
            .get(&id)
            .copied()
            .ok_or_else(|| internal_err(msg::param_not_bound(ctx, id)))
    }
}
