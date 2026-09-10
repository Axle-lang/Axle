//! Lane-broadcast lowerings: `Splat` and `LiteralConstruct`.
//!
//! Both produce a `<lanes x elem>` SSA value without touching memory
//! or runtime helpers. `Splat` collapses a single scalar into every
//! lane via the classic `insertelement undef, x, 0` +
//! `shufflevector zero-mask` pair; `LiteralConstruct` chains
//! `insertelement` calls over each user-provided lane value.

use inkwell::values::BasicValueEnum;

use axle_codegen_kernel::downcast;
use axle_common::IntKind;
use axle_hir::{HirExpr, VectorShape};

use super::{vec_llvm_ty, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;

/// `Tx<L>.splat(v)` — replicate `v` across every lane.
pub(super) fn lower_splat<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let scalar = cg.lower_expr(&args[0])?;
    let vec_ty = vec_llvm_ty(cg, shape)?;
    let undef = vec_ty.get_undef();
    let zero_i32 = cg.ir().const_of_kind(IntKind::I32, 0);
    let single = cg
        .ir()
        .insert_element(undef, scalar, zero_i32, labels::LL_VEC_SPLAT)?;
    let mask = cg.context.i32_type().vec_type(shape.lanes).const_zero();
    let splatted = cg
        .ir()
        .shuffle_vector(single, undef, mask, labels::LL_VEC_SPLAT)?;
    Ok(splatted.into())
}

/// `Tx<L>(v0, v1, …, v{L-1})` — literal-list constructor. Chains
/// `insertelement` from a constant `undef` base to fill each lane.
pub(super) fn lower_literal_construct<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() as u32 != shape.lanes {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let vec_ty = vec_llvm_ty(cg, shape)?;
    let mut cur: BasicValueEnum<'ctx> = vec_ty.get_undef().into();
    for (i, arg) in args.iter().enumerate() {
        let val = cg.lower_expr(arg)?;
        let i32_ty = cg.context.i32_type();
        let idx = cg.ir().const_int_of(i32_ty, i as u64, false);
        let next = cg.ir().insert_element(
            downcast::expect_vector(cur, "vector literal accumulator is a vector")?,
            val,
            idx,
            labels::LL_VEC_SPLAT,
        )?;
        cur = next.into();
    }
    Ok(cur)
}
