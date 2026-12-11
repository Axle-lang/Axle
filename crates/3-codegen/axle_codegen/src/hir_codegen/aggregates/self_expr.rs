//! `self` lowering — read the implicit receiver param.

use axle_hir::ParamId;

use axle_codegen_llvm_kernel::ir::Value;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// `self` — loads the implicit receiver pointer.
///
/// `convert_method` injects a compiler-generated `"self"` parameter
/// at position 0 of every method (invisible to the user who writes
/// `self`). `emit_body` records its `ParamId` in `cg.state.bindings.current_self`
/// so this function never needs to assume a fixed index.
pub(in crate::hir_codegen) fn self_expr<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
) -> Result<Value<'ctx>, CodegenError> {
    let self_id = cg
        .state
        .bindings
        .current_self
        .ok_or_else(|| internal_err(msg::SELF_OUTSIDE_METHOD))?;
    // `self` is read-only in const methods (`ParamSlot::Direct`) and mutated in
    // ctors (`ParamSlot::Alloca`); both resolve to a `Value` through the slot's
    // `read`. Routing through `resolve_param` gives the standard "param not
    // bound" diagnostic with the contextual hint.
    let slot = cg.resolve_param(ParamId(self_id), ctx_hint::THIS)?;
    slot.read(cg.ir(), labels::LL_SELF_LOAD)
}
