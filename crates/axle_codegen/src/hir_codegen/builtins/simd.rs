//! SIMD intrinsic lowering — bare-name builtins that emit LLVM
//! vector IR directly, no Rust runtime hop.
//!
//! Today's surface covers the four `i8x16` primitives needed by
//! the SwissTable HashMap probing loop :
//!
//! * `simd_load_i8x16(p : ptr) : i8x16` — `load <16 x i8>, ptr %p`
//! * `simd_splat_i8x16(b : i32) : i8x16` — replicate the low byte
//!   of `b` across every lane (`insertelement` + `shufflevector`).
//! * `simd_eq_i8x16(a, b : i8x16) : i8x16` — `icmp eq` widened to
//!   `<16 x i8>` (-1 in matching lanes, 0 elsewhere) so the
//!   result fits the same shape as its operands.
//! * `simd_movemask_i8x16(v : i8x16) : i32` — extract the MSB of
//!   each lane into a 16-bit mask, then zero-extend to `i32` so
//!   the caller can scan bits with the existing integer helpers.
//!
//! Lowerings stay portable LLVM (`icmp` / `bitcast` / `zext`) —
//! the x86 `pmovmskb` / NEON `vqmovn` instructions come out of
//! the InstCombine + DAG legalisation passes when the target
//! triple supports them, so we don't need to bind the platform
//! intrinsic by hand.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::HirExpr;
use inkwell::types::VectorType;
use inkwell::values::{BasicValueEnum, IntValue};
use inkwell::IntPredicate;

fn i8x16_ty<'ctx>(cg: &ProgramCodegen<'ctx, '_>) -> VectorType<'ctx> {
    cg.context.i8_type().vec_type(16)
}

/// `simd_load_i8x16(buf : i8[], offset : i64) : i8x16` —
/// unaligned load of 16 bytes starting at `&buf[offset]`. Taking
/// the base + offset lets call sites stay in pure Axle (no
/// address-of operator) — the GEP is fused into the lowering
/// here.
pub(super) fn lower_load_i8x16<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 2 {
        return Err(internal_err(msg::builtin_id_out_of_range(0)));
    }
    let buf = cg.lower_expr(&args[0])?.into_pointer_value();
    let off = cg.lower_expr(&args[1])?.into_int_value();
    let i8_ty = cg.context.i8_type();
    // SAFETY: caller responsible for `offset + 16 <= len(buf)` —
    // the SwissTable layout adds a 16-byte trailing mirror so this
    // bound is held by construction at every probe site.
    let elt_ptr = unsafe {
        cg.mcg
            .builder
            .build_in_bounds_gep(i8_ty, buf, &[off], labels::LL_HEAP_PTR_LOAD)?
    };
    let vec_ty = i8x16_ty(cg);
    let loaded = cg
        .mcg
        .builder
        .build_load(vec_ty, elt_ptr, labels::LL_HEAP_PTR_LOAD)?;
    // Probe offsets are arbitrary bytes — force alignment=1 so LLVM
    // doesn't lower to an aligned `movdqa` that segfaults on the
    // common unaligned case.
    if let BasicValueEnum::VectorValue(v) = loaded {
        v.as_instruction()
            .ok_or_else(|| internal_err(msg::SIMD_LOAD_NO_INSTRUCTION))?
            .set_alignment(1)
            .map_err(|_| internal_err(msg::SIMD_LOAD_SET_ALIGNMENT_FAILED))?;
    }
    Ok(loaded)
}

/// `simd_splat_i8x16(b : i32) : i8x16` — replicate the low byte
/// across every lane.
pub(super) fn lower_splat_i8x16<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::builtin_id_out_of_range(0)));
    }
    let raw = cg.lower_expr(&args[0])?.into_int_value();
    // Take the low 8 bits of the i32 — the user-visible signature
    // is `i32` because Axle has no `i8` literal at the source
    // level today, but the lane is i8.
    let i8_ty = cg.context.i8_type();
    let byte = cg
        .mcg
        .builder
        .build_int_truncate(raw, i8_ty, labels::LL_NOOP)?;
    let vec_ty = i8x16_ty(cg);
    let undef = vec_ty.get_undef();
    let zero_i32 = cg.context.i32_type().const_zero();
    let single = cg
        .mcg
        .builder
        .build_insert_element(undef, byte, zero_i32, labels::LL_NOOP)?;
    // Shuffle with an all-zeros mask : every lane takes element 0
    // from the source vector → splat.
    let mask = cg.context.i32_type().vec_type(16).const_zero();
    let splatted = cg
        .mcg
        .builder
        .build_shuffle_vector(single, undef, mask, labels::LL_NOOP)?;
    Ok(splatted.into())
}

/// `simd_eq_i8x16(a, b : i8x16) : i8x16` — lane-wise equality.
/// Returns -1 (`0xFF`) in lanes where `a == b`, 0 elsewhere — the
/// canonical "boolean lane" shape SwissTable's `movemask` step
/// consumes.
pub(super) fn lower_eq_i8x16<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 2 {
        return Err(internal_err(msg::builtin_id_out_of_range(0)));
    }
    let a = cg.lower_expr(&args[0])?.into_vector_value();
    let b = cg.lower_expr(&args[1])?.into_vector_value();
    // `icmp eq` on a vector returns `<16 x i1>`. `sext` widens to
    // `<16 x i8>` so the result type matches the operands and
    // `movemask` can take its MSB directly.
    let cmp = cg
        .mcg
        .builder
        .build_int_compare(IntPredicate::EQ, a, b, labels::LL_NOOP)?;
    let widened = cg
        .mcg
        .builder
        .build_int_s_extend(cmp, i8x16_ty(cg), labels::LL_NOOP)?;
    Ok(widened.into())
}

/// `simd_movemask_i8x16(v : i8x16) : i32` — extract MSB of each
/// lane. Implemented portably via the LLVM `bitcast <16 x i1>`
/// trick : icmp-against-zero gives the boolean mask, bitcast to
/// `i16` packs the bits, zext to `i32` lets the caller use the
/// integer helpers (`bit::trailingZeros`, `&`, etc.).
pub(super) fn lower_movemask_i8x16<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::builtin_id_out_of_range(0)));
    }
    let v = cg.lower_expr(&args[0])?.into_vector_value();
    // The SwissTable convention : lane bit i set iff lane i's
    // high bit is set. `icmp slt v, 0` gives that as `<16 x i1>`;
    // bitcast packs it into `i16` (low bit = lane 0).
    let zero = i8x16_ty(cg).const_zero();
    let cmp = cg
        .mcg
        .builder
        .build_int_compare(IntPredicate::SLT, v, zero, labels::LL_NOOP)?;
    let i16_ty = cg.context.i16_type();
    let packed: IntValue<'ctx> = cg
        .mcg
        .builder
        .build_bit_cast(cmp, i16_ty, labels::LL_NOOP)?
        .into_int_value();
    let i32_ty = cg.context.i32_type();
    let widened = cg
        .mcg
        .builder
        .build_int_z_extend(packed, i32_ty, labels::LL_NOOP)?;
    Ok(widened.into())
}
