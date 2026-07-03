//! `v.withLane(k, x)` — non-destructive lane insertion (`insertelement`).
//!
//! Produces a NEW `<lanes x elem>` equal to `v` with lane `k` set to
//! `x`. Sema (E0716) guarantees `k` const in `[0, lanes)` and `x` of
//! the lane scalar type. The original `v` is unchanged (SSA value).

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_codegen_kernel::expect_vector;
use axle_hir::{HirExpr, VectorShape};
use inkwell::values::BasicValueEnum;

/// `v.withLane(k, x)` — insert `x` into lane `k`, return the new vector.
pub(super) fn lower_insert<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    _shape: VectorShape,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 3 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let v = expect_vector(cg.lower_expr(&args[0])?, "withLane receiver is a vector")?;
    let idx = cg.lower_int(&args[1])?;
    let x = cg.lower_expr(&args[2])?;
    let out = cg
        .mcg
        .builder
        .build_insert_element(v, x, idx, labels::LL_VEC_INSERT)?;
    Ok(out.into())
}
