//! Numeric coercion helpers — widening / narrowing operands to a
//! common LLVM type. Shared between `ops::arith` and `ops::cmp` so
//! a mixed pair like `i32 == f64` doesn't crash inkwell inside
//! `into_int_value`.

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::HirType;
use inkwell::values::BasicValueEnum;

/// Widen / narrow a numeric operand so its LLVM type matches the
/// arithmetic result width. Handles:
/// * int → wider int (`sext`) or narrower int (`trunc`).
/// * int → float (`sitofp`).
/// * float → wider float (`fpext`) or narrower float (`fptrunc`).
///
/// Non-numeric operands are passed through unchanged — sema should
/// have rejected the op before we got here.
pub(in crate::hir_codegen) fn coerce_numeric<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
    target: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let target_ll = cg.mcg.type_mapper.map(target)?;
    if v.get_type() == target_ll {
        return Ok(v);
    }
    let b = &cg.mcg.builder;
    match target {
        HirType::F32 | HirType::F64 => {
            let f_target = target_ll.into_float_type();
            match v {
                BasicValueEnum::IntValue(i) => Ok(b
                    .build_signed_int_to_float(i, f_target, labels::LL_SITOFP)?
                    .into()),
                BasicValueEnum::FloatValue(f) => {
                    let src_w = float_bits(f.get_type());
                    let dst_w = float_bits(f_target);
                    if src_w < dst_w {
                        Ok(b.build_float_ext(f, f_target, labels::LL_FPEXT)?.into())
                    } else {
                        Ok(b.build_float_trunc(f, f_target, labels::LL_FPTRUNC)?.into())
                    }
                }
                // Non-numeric source (pointer / vector / …) — pass through
                // and let the caller's `into_*_value` surface the mismatch
                // if the value is genuinely the wrong shape.
                _ => Ok(v),
            }
        }
        HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64 => {
            // `v` may be a pointer (e.g. `null` literal flowing into a
            // numeric slot — sema lets that through on a handful of
            // tolerant paths). Only sext / trunc when the source is
            // genuinely integer-shaped; otherwise pass through and
            // let the later `into_*_value` dispatch surface the
            // mismatch.
            let BasicValueEnum::IntValue(i) = v else {
                return Ok(v);
            };
            let i_target = target_ll.into_int_type();
            let src_w = i.get_type().get_bit_width();
            let dst_w = i_target.get_bit_width();
            if src_w == dst_w {
                Ok(i.into())
            } else if src_w < dst_w {
                // i1 (bool) must zero-extend: `true` is the bit
                // pattern `1`, so sign-extending would yield `-1`
                // instead of `1` for the wider type. Every other
                // integer width is signed in Axle and uses sext.
                if src_w == 1 {
                    Ok(b.build_int_z_extend(i, i_target, labels::LL_ZEXT)?.into())
                } else {
                    Ok(b.build_int_s_extend(i, i_target, labels::LL_SEXT)?.into())
                }
            } else {
                Ok(b.build_int_truncate(i, i_target, labels::LL_TRUNC)?.into())
            }
        }
        // Non-numeric target — leave untouched; the later `into_*_value`
        // dispatch will surface the mismatch.
        _ => Ok(v),
    }
}

/// Bit-width of a float type. inkwell lacks a direct getter, so
/// compare against the context's `f32_type` / `f64_type` singletons.
///
/// Axle's HIR only has `F32` / `F64`, so every float reaching here
/// must be one of the two. A `debug_assert` traps unexpected widths
/// (f16 / f128 / bfloat) early instead of silently returning a
/// wrong width that would mis-route the fpext / fptrunc decision in
/// [`coerce_numeric`].
pub(in crate::hir_codegen) fn float_bits(ty: inkwell::types::FloatType<'_>) -> u32 {
    let ctx = ty.get_context();
    if ty == ctx.f64_type() {
        64
    } else if ty == ctx.f32_type() {
        32
    } else {
        debug_assert!(
            false,
            "float_bits hit an unexpected width — Axle's HIR only emits F32 / F64"
        );
        // Conservative release fallback: read the bit width from the
        // type's `size_of` constant. `0` keeps the caller's comparison
        // deterministic when the constant isn't foldable, at the cost
        // of a wrong fpext/fptrunc — but the debug-assert above will
        // already have aborted in dev / CI.
        ty.size_of().get_zero_extended_constant().unwrap_or(0) as u32 * 8
    }
}

/// `true` iff `ty` is one of the HIR float types.
pub(in crate::hir_codegen) fn is_float(ty: &HirType) -> bool {
    matches!(ty, HirType::F32 | HirType::F64)
}

/// Pick the wider of two numeric types so both operands can coerce
/// to a common LLVM shape before dispatching to int vs float
/// arithmetic / comparison. Mirrors
/// `axle_sema::assignability::promote_numeric` without pulling the
/// `axle_sema` dependency across the layer boundary.
///
/// Returns `None` if either operand is non-numeric — the caller
/// falls back to the original `lhs` type, matching sema's behaviour
/// when assignability already accepted the pair.
pub(in crate::hir_codegen) fn promote_pair(a: &HirType, b: &HirType) -> Option<HirType> {
    fn rank(t: &HirType) -> Option<(u8, bool)> {
        // (width-in-priority-order, is_float)
        Some(match t {
            HirType::I8 => (1, false),
            HirType::I16 => (2, false),
            HirType::I32 => (3, false),
            HirType::I64 => (4, false),
            HirType::F32 => (5, true),
            HirType::F64 => (6, true),
            _ => return None,
        })
    }
    let (ra, _) = rank(a)?;
    let (rb, _) = rank(b)?;
    Some(if ra >= rb { a.clone() } else { b.clone() })
}
