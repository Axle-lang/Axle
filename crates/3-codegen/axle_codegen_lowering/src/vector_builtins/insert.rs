//! `v.withLane(k, x)` — non-destructive lane insertion (`insertelement`).
//!
//! Produces a NEW `<lanes x elem>` equal to `v` with lane `k` set to
//! `x`. Sema (E0716) guarantees `k` const in `[0, lanes)` and `x` of
//! the lane scalar type. The original `v` is unchanged (SSA value).

use axle_hir_core::vector::VectorShape;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::Value;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;

/// `v.withLane(k, x)` — insert `x` into lane `k`, return the new vector.
pub(super) fn lower_insert<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    _shape: VectorShape,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    if args.len() != 3 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let v = downcast::expect_vector(cg.lower_expr(&args[0])?, msg::WITHLANE_RECEIVER_IS_A_VECTOR)?;
    let idx = cg.lower_int(&args[1])?;
    let x = cg.lower_expr(&args[2])?;
    let out = cg.ir().insert_element(v, x, idx, labels::LL_VEC_INSERT)?;
    Ok(out.into())
}
