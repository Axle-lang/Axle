//! Lane-blending ops: `Select` (masked) and `Shuffle` (permute).
//!
//! These reuse pure LLVM ops (`select` / `shufflevector`) with no
//! runtime trampoline — neither benefits from CPU-specific kernels at
//! the granularity we dispatch.

use super::{vec_llvm_ty, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, VectorShape};
use inkwell::values::BasicValueEnum;
use inkwell::IntPredicate;

/// `Tx<L>.select(mask, a, b)` — masked blend.
///
/// `mask` is an `iNxL` vector where lane `i` is non-zero iff the
/// result should take `a[i]`. We collapse it to `<L x i1>` via
/// `icmp ne 0` then emit LLVM's `select`. Sema (E0716) is the line
/// of defence on mask shape; we only sanity-check the LLVM result
/// type matches `<lanes x elem>` since LLVM accepts a wide range of
/// `select` shapes silently.
pub(super) fn lower_select<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 3 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let mask_vec = cg.lower_expr(&args[0])?.into_vector_value();
    let a_vec = cg.lower_expr(&args[1])?.into_vector_value();
    let b_vec = cg.lower_expr(&args[2])?.into_vector_value();
    let mask_ll_ty = mask_vec.get_type();
    let zero = mask_ll_ty.const_zero();
    let cmp = cg.mcg.builder.build_int_compare(
        IntPredicate::NE,
        mask_vec,
        zero,
        labels::LL_VEC_SELECT,
    )?;
    let blended = cg
        .mcg
        .builder
        .build_select(cmp, a_vec, b_vec, labels::LL_VEC_SELECT)?;
    let want = vec_llvm_ty(cg, shape)?;
    if blended.get_type() != want.into() {
        return Err(internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE));
    }
    Ok(blended)
}

/// `Tx<L>.shuffle(v, indices)` — permute lanes of `v` by a const
/// index vector.
///
/// LLVM's `shufflevector` requires the mask to be a CONSTANT
/// `<lanes x i32>` vector. Sema (E0716) validates the indices
/// argument shape; reaching codegen with a non-const mask means
/// that check was bypassed and LLVM IR verification will reject
/// the module at link time.
pub(super) fn lower_shuffle<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 2 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let v_in = cg.lower_expr(&args[0])?.into_vector_value();
    let mask = cg.lower_expr(&args[1])?.into_vector_value();
    let want = vec_llvm_ty(cg, shape)?;
    let undef = want.get_undef();
    let out = cg
        .mcg
        .builder
        .build_shuffle_vector(v_in, undef, mask, labels::LL_VEC_SHUFFLE)?;
    // Symmetric with `lower_select`: LLVM derives the shuffle result
    // width from the index mask, so a mask whose lane count drifts from
    // `shape` would silently yield the wrong vector width.
    if out.get_type() != want {
        return Err(internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE));
    }
    Ok(out.into())
}
