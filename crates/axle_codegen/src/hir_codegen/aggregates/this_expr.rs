//! `this` / `self` lowering — read the implicit receiver param.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_hir::{HirType, ParamId};
use inkwell::values::BasicValueEnum;

/// `this` — loads the implicit receiver pointer.
///
/// `convert_method` injects a compiler-generated `"self"` parameter
/// at position 0 of every method (invisible to the user who writes
/// `this`). `emit_body` records its `ParamId` in `cg.state.bindings.current_this`
/// so this function never needs to assume a fixed index.
pub(in crate::hir_codegen) fn this_expr<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let self_id = cg
        .state
        .bindings
        .current_this
        .ok_or_else(|| internal_err(msg::THIS_OUTSIDE_METHOD))?;
    // `self` is read-only in const methods (`ParamSlot::Direct`)
    // and mutated in ctors (`ParamSlot::Alloca`). Both shapes
    // resolve to the same `BasicValueEnum` — a direct value or a
    // load from the alloca — through the slot's `read` helper.
    // Route through `resolve_param` so the standard "param not bound"
    // diagnostic carries the contextual hint. A missing `self` slot
    // here means `bind_parameters` skipped the implicit receiver — a
    // sema/codegen wiring bug, not a user error.
    let slot = cg.resolve_param(ParamId(self_id), ctx_hint::THIS)?;
    let ty = cg.mcg.type_mapper.map(result_ty)?;
    slot.read(&cg.mcg.builder, ty, labels::LL_THIS_LOAD)
}
