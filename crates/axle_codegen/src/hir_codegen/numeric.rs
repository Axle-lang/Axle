//! Numeric coercion helpers — widening / narrowing operands to a
//! common LLVM type.
//!
//! Extracted from `hir_codegen::ops` so arithmetic *and* comparison
//! lowering share one source of truth. Audit `AXLE_AUDIT.md` §3.2:
//! `cmp` must also coerce before dispatching int vs float, or a
//! mixed `i32 == f64` crashes inkwell inside `into_int_value`.

use super::HirCodegen;
use crate::error::{internal_err, CodegenError};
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
pub(crate) fn coerce_numeric<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
    target: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let target_ll = cg.type_mapper.map(target)?;
    if v.get_type() == target_ll {
        return Ok(v);
    }
    let b = &cg.builder;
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
                other => Err(internal_err(format!(
                    "arith coerce: non-numeric LLVM operand for float target: {:?}",
                    other.get_type()
                ))),
            }
        }
        HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64 => {
            let i_target = target_ll.into_int_type();
            let i = v.into_int_value();
            let src_w = i.get_type().get_bit_width();
            let dst_w = i_target.get_bit_width();
            if src_w < dst_w {
                Ok(b.build_int_s_extend(i, i_target, labels::LL_SEXT)?.into())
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
pub(crate) fn float_bits(ty: inkwell::types::FloatType<'_>) -> u32 {
    let ctx = ty.get_context();
    if ty == ctx.f64_type() {
        64
    } else if ty == ctx.f32_type() {
        32
    } else {
        // Fallback for uncommon float widths (f16 / f128).
        ty.size_of().get_zero_extended_constant().unwrap_or(0) as u32 * 8
    }
}

/// `true` iff `ty` is one of the HIR float types.
pub(crate) fn is_float(ty: &HirType) -> bool {
    matches!(ty, HirType::F32 | HirType::F64)
}

/// Pick the wider of two numeric types so both operands can coerce
/// to a common LLVM shape before dispatching to int vs float
/// comparison / arithmetic. Mirrors
/// `axle_sema::assignability::promote_numeric` without pulling the
/// `axle_sema` dependency across the layer boundary (audit rule R-06).
///
/// Returns `None` if either operand is non-numeric — the caller
/// falls back to the original `lhs` type, matching sema's behaviour
/// when assignability already accepted the pair.
pub(crate) fn promote_pair(a: &HirType, b: &HirType) -> Option<HirType> {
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
