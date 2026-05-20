//! Codegen for `HirStmtKind::ArrayFill` / `HirStmtKind::ArrayCopy`.
//!
//! These stmts are synthesised by sema's
//! `axle_sema::hir_builder::transforms::array_idioms` pass when the
//! body of a `for i of lo..hi` loop matches one of two shapes:
//!
//!   1. **Constant fill** — `arr[i] = byte_const`. Lowered here to
//!      `@llvm.memset(arr + lo, byte, (hi - lo) * sizeof(elem))`.
//!   2. **Element copy** — `dst[i] = src[i]` (distinct buffers).
//!      Lowered here to
//!      `@llvm.memcpy(dst + lo, src + lo, (hi - lo) * sizeof(elem))`.
//!
//! The match / soundness gates live in sema (see the rewriter for
//! the full list); codegen now only emits the intrinsic.
//!
//! The previous codegen-side matcher (`try_lower_array_fill_or_copy`)
//! was retired — codegen no longer inspects loop bodies for idioms.

use super::super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirArrayCopyStmt, HirArrayFillStmt, HirExpr, HirRangeBinary, HirType};
use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};

/// Entry point for `HirStmtKind::ArrayFill`. Sema guarantees `value`
/// is byte-replicable for `elem_ty` and `dst.ty` is pointer-like.
pub(in crate::hir_codegen) fn lower_array_fill<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    af: &HirArrayFillStmt,
) -> Result<(), CodegenError> {
    let byte = byte_replicable_value(cg, &af.value, &af.elem_ty)
        .ok_or_else(|| internal_err(msg::ARRAY_FILL_VALUE_NOT_REPLICABLE))?;
    emit_memset_for_range(cg, &af.dst, &af.range, &af.elem_ty, byte)
}

/// Entry point for `HirStmtKind::ArrayCopy`. Sema guarantees both
/// receivers are pointer-like and share the same element type. The
/// same-SSA-pointer guard remains here as a defensive check — sema
/// can only filter on textual identity, not LLVM SSA identity.
pub(in crate::hir_codegen) fn lower_array_copy<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ac: &HirArrayCopyStmt,
) -> Result<(), CodegenError> {
    emit_memcpy_for_range(cg, &ac.dst, &ac.src, &ac.range, &ac.elem_ty)
}

/// Returns `Some(byte)` if `value` is a constant literal whose
/// storage bytes are all the same — that's the only shape
/// `llvm.memset` can fill in one call.
///
/// All analysis happens at the HIR level: we never call `lower_expr`
/// here. Earlier versions lowered first and inspected the LLVM
/// `IntValue`, leaving orphan IR in the current basic block whenever
/// the byte check then failed. The HIR-only path keeps the BB clean
/// when the memset idiom doesn't apply.
fn byte_replicable_value<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: &HirExpr,
    elem_hir: &HirType,
) -> Option<IntValue<'ctx>> {
    let byte = try_extract_byte_from_hir(value, elem_hir)?;
    Some(cg.context.i8_type().const_int(byte as u64, false))
}

/// Storage byte size of an array element type. Only the primitives
/// the array-init lowerer actually accepts.
fn storage_byte_size(elem: &HirType) -> Option<u32> {
    Some(match elem {
        HirType::Bool | HirType::I8 => 1,
        HirType::I16 => 2,
        HirType::I32 | HirType::F32 | HirType::Char => 4,
        HirType::I64 | HirType::F64 => 8,
        _ => return None,
    })
}

fn try_extract_byte_from_hir(value: &HirExpr, elem_hir: &HirType) -> Option<u8> {
    use axle_hir::HirExprKind;
    let bytes = storage_byte_size(elem_hir)?;
    let raw: u64 = match &value.kind {
        HirExprKind::IntLiteral(v) => *v as u64,
        HirExprKind::BoolLiteral(b) => {
            if *b {
                1
            } else {
                0
            }
        }
        HirExprKind::CharLiteral(c) => *c as u32 as u64,
        HirExprKind::NullLiteral => 0,
        HirExprKind::FloatLiteral(f) => match elem_hir {
            HirType::F32 => (*f as f32).to_bits() as u64,
            HirType::F64 => f.to_bits(),
            _ => return None,
        },
        _ => return None,
    };
    let lowest = (raw & 0xFF) as u8;
    let mut tiled: u64 = 0;
    for i in 0..bytes {
        tiled |= (lowest as u64) << (i * 8);
    }
    let mask: u64 = if bytes >= 8 {
        u64::MAX
    } else {
        (1u64 << (bytes * 8)) - 1
    };
    if (raw & mask) == (tiled & mask) {
        Some(lowest)
    } else {
        None
    }
}

fn emit_memset_for_range<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    range: &HirRangeBinary,
    elem_hir: &HirType,
    byte: IntValue<'ctx>,
) -> Result<(), CodegenError> {
    let storage_ty = cg.mcg.type_mapper.array_elem_storage_type(elem_hir)?;
    let elem_size = storage_ty
        .size_of()
        .ok_or_else(|| internal_err(msg::MEMSET_IDIOM_UNSIZED))?;
    let buffer = resolve_array_buffer_ptr(cg, receiver)?;
    // Buffer is a typed array of `storage_ty` — its natural alignment
    // is the element's byte size for primitive scalars (i32 → 4,
    // i64 → 8, f64 → 8, …). Pass that through so LLVM can widen
    // the lowered memset to vector stores ; aggregates fall back to 1.
    let align = super::super::aggregates::array::scalar_byte_size(storage_ty).unwrap_or(1) as u32;

    let (start_offset_bytes, total_bytes) = compute_byte_extent(cg, range, elem_size, storage_ty)?;
    let dst = if is_zero_constant(start_offset_bytes) {
        buffer
    } else {
        let i8_ty = cg.context.i8_type();
        unsafe {
            cg.mcg.builder.build_in_bounds_gep(
                i8_ty,
                buffer,
                &[start_offset_bytes],
                labels::LL_INDEX_GEP,
            )?
        }
    };
    cg.mcg.builder.build_memset(dst, align, byte, total_bytes)?;
    cg.invalidate_loads_through_buffer();
    Ok(())
}

fn emit_memcpy_for_range<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    dst_recv: &HirExpr,
    src_recv: &HirExpr,
    range: &HirRangeBinary,
    elem_hir: &HirType,
) -> Result<(), CodegenError> {
    let storage_ty = cg.mcg.type_mapper.array_elem_storage_type(elem_hir)?;
    let elem_size = storage_ty
        .size_of()
        .ok_or_else(|| internal_err(msg::MEMCPY_IDIOM_UNSIZED))?;
    // Same natural-alignment logic as `emit_memset_for_range` —
    // both arrays carry the same element type so a single align
    // value applies to both `dst` and `src`.
    let align = super::super::aggregates::array::scalar_byte_size(storage_ty).unwrap_or(1) as u32;
    let dst_buffer = resolve_array_buffer_ptr(cg, dst_recv)?;
    let src_buffer = resolve_array_buffer_ptr(cg, src_recv)?;
    if is_same_buffer(dst_buffer, src_buffer) {
        // Source and destination resolve to the same SSA buffer:
        // `arr[i] = arr[i]` is a no-op, but `llvm.memcpy` over an
        // overlapping range is UB. Emit nothing.
        return Ok(());
    }

    let (start_offset_bytes, total_bytes) = compute_byte_extent(cg, range, elem_size, storage_ty)?;
    let i8_ty = cg.context.i8_type();
    let dst_ptr = if is_zero_constant(start_offset_bytes) {
        dst_buffer
    } else {
        unsafe {
            cg.mcg.builder.build_in_bounds_gep(
                i8_ty,
                dst_buffer,
                &[start_offset_bytes],
                labels::LL_INDEX_GEP,
            )?
        }
    };
    let src_ptr = if is_zero_constant(start_offset_bytes) {
        src_buffer
    } else {
        unsafe {
            cg.mcg.builder.build_in_bounds_gep(
                i8_ty,
                src_buffer,
                &[start_offset_bytes],
                labels::LL_INDEX_GEP,
            )?
        }
    };
    // Small constant-size copies route through `@llvm.memcpy.inline`
    // so LLVM lowers them to a fixed load+store sequence rather than
    // a libc memcpy call. Larger / dynamic sizes fall back to the
    // regular intrinsic where LLVM's own heuristics pick the form.
    use super::super::optimization::intrinsics::memcpy_inline::{
        emit_memcpy_inline, MEMCPY_INLINE_MAX_BYTES,
    };
    if let Some(n) = total_bytes.get_zero_extended_constant() {
        if n > 0 && n <= MEMCPY_INLINE_MAX_BYTES {
            emit_memcpy_inline(cg, dst_ptr, src_ptr, n, align)?;
            cg.invalidate_loads_through_buffer();
            return Ok(());
        }
    }
    cg.mcg
        .builder
        .build_memcpy(dst_ptr, align, src_ptr, align, total_bytes)?;
    cg.invalidate_loads_through_buffer();
    Ok(())
}

fn is_same_buffer<'ctx>(a: PointerValue<'ctx>, b: PointerValue<'ctx>) -> bool {
    use inkwell::values::AsValueRef;
    a.as_value_ref() == b.as_value_ref()
}

fn resolve_array_buffer_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
) -> Result<PointerValue<'ctx>, CodegenError> {
    match super::super::mem::receiver_base_ptr(cg, receiver, labels::LL_ARR_TMP) {
        Ok(p) => Ok(p),
        Err(_) => {
            let v = cg.lower_expr(receiver)?;
            match v {
                BasicValueEnum::PointerValue(p) => Ok(p),
                _ => Err(internal_err(msg::MEMSET_MEMCPY_RECV_NOT_PTR)),
            }
        }
    }
}

fn compute_byte_extent<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    range: &HirRangeBinary,
    elem_size: IntValue<'ctx>,
    elem_storage_ty: inkwell::types::BasicTypeEnum<'ctx>,
) -> Result<(IntValue<'ctx>, IntValue<'ctx>), CodegenError> {
    let i64_ty = cg.context.i64_type();
    let lo_v = cg.lower_expr(&range.lo)?.into_int_value();
    let hi_v = cg.lower_expr(&range.hi)?.into_int_value();
    let lo_i64 = cg.mcg.builder.build_int_s_extend_or_bit_cast(
        lo_v,
        i64_ty,
        labels::LL_ARR_FILL_COUNT_I64,
    )?;
    let hi_i64 = cg.mcg.builder.build_int_s_extend_or_bit_cast(
        hi_v,
        i64_ty,
        labels::LL_ARR_FILL_COUNT_I64,
    )?;
    let count = cg
        .mcg
        .builder
        .build_int_sub(hi_i64, lo_i64, labels::LL_ARR_FILL_COUNT_I64)?;
    let count = if range.inclusive {
        let one = i64_ty.const_int(1, false);
        cg.mcg
            .builder
            .build_int_add(count, one, labels::LL_ARR_FILL_COUNT_I64)?
    } else {
        count
    };
    if let Some(s) = super::super::aggregates::array::scalar_byte_size(elem_storage_ty) {
        if let (Some(lo_const), Some(count_const)) = (
            lo_i64.get_zero_extended_constant(),
            count.get_zero_extended_constant(),
        ) {
            let start = i64_ty.const_int(lo_const.saturating_mul(s), false);
            let total = i64_ty.const_int(count_const.saturating_mul(s), false);
            return Ok((start, total));
        }
    }
    let start_offset_bytes =
        cg.mcg
            .builder
            .build_int_mul(lo_i64, elem_size, labels::LL_ARR_FILL_BYTES)?;
    let total_bytes = cg
        .mcg
        .builder
        .build_int_mul(count, elem_size, labels::LL_ARR_FILL_BYTES)?;
    Ok((start_offset_bytes, total_bytes))
}

fn is_zero_constant<'ctx>(v: IntValue<'ctx>) -> bool {
    if !v.is_const() {
        return false;
    }
    matches!(v.get_zero_extended_constant(), Some(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirExpr, HirExprKind, HirNodeId, HirType};

    fn lit(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    #[test]
    fn non_replicable_i32_returns_none() {
        let e = lit(HirExprKind::IntLiteral(0x12345678), HirType::I32);
        assert_eq!(try_extract_byte_from_hir(&e, &HirType::I32), None);
    }

    #[test]
    fn replicable_i32_returns_byte() {
        let e = lit(HirExprKind::IntLiteral(0x01010101), HirType::I32);
        assert_eq!(try_extract_byte_from_hir(&e, &HirType::I32), Some(0x01));
        let z = lit(HirExprKind::IntLiteral(0), HirType::I64);
        assert_eq!(try_extract_byte_from_hir(&z, &HirType::I64), Some(0));
        let neg1 = lit(HirExprKind::IntLiteral(-1), HirType::I8);
        assert_eq!(try_extract_byte_from_hir(&neg1, &HirType::I8), Some(0xFF));
    }

    #[test]
    fn bool_literal_is_replicable() {
        let t = lit(HirExprKind::BoolLiteral(true), HirType::Bool);
        assert_eq!(try_extract_byte_from_hir(&t, &HirType::Bool), Some(1));
        let f = lit(HirExprKind::BoolLiteral(false), HirType::Bool);
        assert_eq!(try_extract_byte_from_hir(&f, &HirType::Bool), Some(0));
    }

    #[test]
    fn null_literal_is_replicable_zero() {
        let n = lit(HirExprKind::NullLiteral, HirType::I64);
        assert_eq!(try_extract_byte_from_hir(&n, &HirType::I64), Some(0));
    }

    #[test]
    fn non_literal_expression_returns_none() {
        let local = lit(HirExprKind::Local(axle_hir::LocalId::new(0)), HirType::I32);
        assert_eq!(try_extract_byte_from_hir(&local, &HirType::I32), None);
    }
}
