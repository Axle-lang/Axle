//! Lane-broadcast lowerings: `Splat` and `LiteralConstruct`.
//!
//! Both produce a `<lanes x elem>` SSA value without touching memory
//! or runtime helpers. `Splat` collapses a single scalar into every
//! lane via the canonical `insertelement poison, x, 0` +
//! `shufflevector zero-mask` pair; `LiteralConstruct` chains
//! `insertelement` calls over each user-provided lane value.

use axle_common::IntBits;
use axle_hir_core::vector::VectorShape;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::Value;
use axle_codegen_llvm_kernel::widths::SignFill;

use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::vector_builtins::{vec_llvm_ty, ProgramCodegen};

/// `Tx<L>.splat(v)` — replicate `v` across every lane.
pub(in crate::vector_builtins) fn lower_splat<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }

    let scalar = cg.lower_expr(&args[0])?;
    let vec_ty = vec_llvm_ty(cg, shape)?;
    let unread = vec_ty.poison();
    let i32_ty = cg.types().int(IntBits::B32);
    let lane_zero = cg.ir().const_bits(i32_ty, 0, SignFill::Zeroed);
    let single = cg
        .ir()
        .insert_element(unread, scalar, lane_zero, labels::LL_VEC_SPLAT)?;
    let mask = cg
        .types()
        .vector(i32_ty, shape.lanes)
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE))?
        .const_zero();
    let splatted = cg
        .ir()
        .shuffle_vector(single, unread, mask, labels::LL_VEC_SPLAT)?;
    Ok(splatted.into())
}

/// `Tx<L>(v0, v1, …, v{L-1})` — literal-list constructor. Chains
/// `insertelement` from a constant `poison` base to fill each lane.
pub(in crate::vector_builtins) fn lower_literal_construct<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    if args.len() as u32 != shape.lanes {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }

    let vec_ty = vec_llvm_ty(cg, shape)?;
    let i32_ty = cg.types().int(IntBits::B32);
    let mut cur: Value<'ctx> = vec_ty.poison().into();
    for (i, arg) in args.iter().enumerate() {
        let val = cg.lower_expr(arg)?;
        let idx = cg.ir().const_bits(i32_ty, i as u64, SignFill::Zeroed);
        let next = cg.ir().insert_element(
            downcast::expect_vector(cur, msg::VECTOR_LITERAL_ACCUMULATOR_IS_A_VECTOR)?,
            val,
            idx,
            labels::LL_VEC_LITERAL,
        )?;
        cur = next.into();
    }

    Ok(cur)
}
