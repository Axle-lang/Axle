//! Lane-broadcast lowerings: `Splat` and `LiteralConstruct`.
//!
//! Both produce a `<lanes x elem>` SSA value without touching memory
//! or runtime helpers. `Splat` collapses a single scalar into every
//! lane via the classic `insertelement undef, x, 0` +
//! `shufflevector zero-mask` pair; `LiteralConstruct` chains
//! `insertelement` calls over each user-provided lane value.

use super::{vec_llvm_ty, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, VectorElem};
use inkwell::values::BasicValueEnum;

/// `Tx<L>.splat(v)` — replicate `v` across every lane.
pub(super) fn lower_splat<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: VectorElem,
    lanes: u32,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let scalar = cg.lower_expr(&args[0])?;
    let vec_ty = vec_llvm_ty(cg, elem, lanes)?;
    let undef = vec_ty.get_undef();
    let zero_i32 = cg.context.i32_type().const_zero();
    let single =
        cg.mcg
            .builder
            .build_insert_element(undef, scalar, zero_i32, labels::LL_VEC_SPLAT)?;
    let mask = cg.context.i32_type().vec_type(lanes).const_zero();
    let splatted =
        cg.mcg
            .builder
            .build_shuffle_vector(single, undef, mask, labels::LL_VEC_SPLAT)?;
    Ok(splatted.into())
}

/// `Tx<L>(v0, v1, …, v{L-1})` — literal-list constructor. Chains
/// `insertelement` from a constant `undef` base to fill each lane.
pub(super) fn lower_literal_construct<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: VectorElem,
    lanes: u32,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() as u32 != lanes {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let vec_ty = vec_llvm_ty(cg, elem, lanes)?;
    let mut cur: BasicValueEnum<'ctx> = vec_ty.get_undef().into();
    for (i, arg) in args.iter().enumerate() {
        let val = cg.lower_expr(arg)?;
        let idx = cg.context.i32_type().const_int(i as u64, false);
        let next = cg.mcg.builder.build_insert_element(
            cur.into_vector_value(),
            val,
            idx,
            labels::LL_VEC_SPLAT,
        )?;
        cur = next.into();
    }
    Ok(cur)
}
