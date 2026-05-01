//! `this` / `self` lowering — read the implicit receiver param.

use super::super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::HirType;
use inkwell::values::BasicValueEnum;

/// `this` — loads the implicit receiver pointer.
///
/// `convert_method` injects a compiler-generated `"self"` parameter
/// at position 0 of every method (invisible to the user who writes
/// `this`). `emit_body` records its `ParamId` in `cg.state.current_this`
/// so this function never needs to assume a fixed index.
pub(in crate::hir_codegen) fn this_expr<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let self_id = cg.state.current_this.ok_or_else(|| {
        internal_err("`this` used outside a method (no self parameter in current function)")
    })?;
    // `self` is read-only in const methods (`ParamSlot::Direct`)
    // and mutated in ctors (`ParamSlot::Alloca`). Both shapes
    // resolve to the same `BasicValueEnum` — a direct value or a
    // load from the alloca — through the slot's `read` helper.
    let slot = cg
        .state
        .params
        .get(&self_id)
        .ok_or_else(|| internal_err(msg::this_param_not_in_map(self_id)))?;
    let ty = cg.mcg.type_mapper.map(result_ty)?;
    slot.read(&cg.mcg.builder, ty, labels::LL_THIS_LOAD)
}
