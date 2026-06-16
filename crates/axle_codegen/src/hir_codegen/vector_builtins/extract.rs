//! `v[k]` / `v.lane(k)` — lane extraction (`extractelement`).
//!
//! Sema (E0716) guarantees `k` is a const in `[0, lanes)`. LLVM's
//! `extractelement` accepts any integer index width, so we lower the
//! already-typed index expression directly — codegen reads, it does
//! not re-derive the lane (CONV-001). Result is the lane scalar.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, VectorShape};
use inkwell::values::BasicValueEnum;

/// `v.lane(k)` — extract lane `k` as `elem`.
pub(super) fn lower_extract<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    _shape: VectorShape,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 2 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let v = cg.lower_expr(&args[0])?.into_vector_value();
    let idx = cg.lower_expr(&args[1])?.into_int_value();
    let elem = cg
        .mcg
        .builder
        .build_extract_element(v, idx, labels::LL_VEC_EXTRACT)?;
    Ok(elem)
}
