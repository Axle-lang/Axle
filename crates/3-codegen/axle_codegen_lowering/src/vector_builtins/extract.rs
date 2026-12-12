//! `v[k]` / `v.lane(k)` — lane extraction (`extractelement`).
//!
//! Sema (E0716) guarantees `k` is a const in `[0, lanes)`. LLVM's
//! `extractelement` accepts any integer index width, so we lower the
//! already-typed index expression directly — codegen reads, it does
//! not re-derive the lane. Result is the lane scalar.

use axle_hir_core::vector::VectorShape;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::Value;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;

/// `v.lane(k)` — extract lane `k` as `elem`.
pub(super) fn lower_extract<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    _shape: VectorShape,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    if args.len() != 2 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let v = downcast::expect_vector(
        cg.lower_expr(&args[0])?,
        msg::LANE_EXTRACT_RECEIVER_IS_A_VECTOR,
    )?;
    let idx = cg.lower_int(&args[1])?;
    let elem = cg.ir().extract_element(v, idx, labels::LL_VEC_EXTRACT)?;
    Ok(elem)
}
