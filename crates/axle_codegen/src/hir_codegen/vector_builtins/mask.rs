//! `Movemask` — pack each lane's MSB into the low `lanes` bits of an
//! `i32`. The canonical post-comparison reducer for SwissTable
//! probing and similar bit-scan patterns.
//!
//! Portable lowering: `icmp slt v, 0` produces `<lanes x i1>`
//! (lane bit set ⇔ original MSB set); a bitcast packs the boolean
//! vector into an `i<lanes>`; a final `zext` widens to `i32`. LLVM
//! folds the sequence to the host's native instruction
//! (x86 `pmovmskb` for `i8x16`, NEON `vqmovn` shapes, etc.) during
//! DAG legalisation, so we don't bind the platform intrinsic by hand.
//!
//! Float lanes are rejected here as a codegen invariant: sema only
//! routes integer-lane `Movemask` today (the legacy
//! `simd_movemask_i8x16` shorthand). When a float surface is added
//! the right path is a bitcast to the integer-lane shape before the
//! compare — keep that change isolated.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, VectorShape};
use inkwell::values::{BasicValueEnum, IntValue};
use inkwell::IntPredicate;
use std::num::NonZeroU32;

pub(super) fn lower_movemask<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    if shape.elem.is_float() {
        return Err(internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE));
    }
    let v = cg.lower_expr(&args[0])?.into_vector_value();
    let lane_ty = v.get_type().get_element_type();
    let zero = lane_ty.into_int_type().vec_type(shape.lanes).const_zero();
    let cmp =
        cg.mcg
            .builder
            .build_int_compare(IntPredicate::SLT, v, zero, labels::LL_VEC_MOVEMASK)?;
    // `<lanes x i1>` bitcasts directly to `i<lanes>` (low bit = lane 0).
    // `lanes` is non-zero by `VectorShape` construction; the
    // `NonZeroU32::new` cannot return `None` here, but we route any
    // future zero-lane shape through the same invariant diagnostic.
    let packed_ty = cg
        .context
        .custom_width_int_type(
            NonZeroU32::new(shape.lanes)
                .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE))?,
        )
        .map_err(|_| internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE))?;
    let packed: IntValue<'ctx> = cg
        .mcg
        .builder
        .build_bit_cast(cmp, packed_ty, labels::LL_VEC_MOVEMASK_PACKED)?
        .into_int_value();
    let i32_ty = cg.context.i32_type();
    let widened = cg
        .mcg
        .builder
        .build_int_z_extend(packed, i32_ty, labels::LL_VEC_MOVEMASK)?;
    Ok(widened.into())
}
