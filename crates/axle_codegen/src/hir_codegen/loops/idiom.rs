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
use axle_hir::{
    ArrayBulkMode, HirArrayCopyStmt, HirArrayFillStmt, HirExpr, HirRangeBinary, HirType,
};
use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};

/// Entry point for `HirStmtKind::ArrayFill`. Sema's
/// `transforms::array_idioms` extracted the memset byte at synthesis
/// time and stamped it on `af.fill_byte`; codegen reads the field
/// directly instead of re-running `extract_fill_byte`.
pub(in crate::hir_codegen) fn lower_array_fill<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    af: &HirArrayFillStmt,
) -> Result<(), CodegenError> {
    let byte = cg.context.i8_type().const_int(af.fill_byte as u64, false);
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
    if !ac.dst.ty.is_pointer_like() || !ac.src.ty.is_pointer_like() {
        return Err(internal_err(msg::ARRAY_COPY_NON_POINTER_RECEIVER));
    }
    emit_memcpy_for_range(cg, &ac.dst, &ac.src, &ac.range, &ac.elem_ty, ac.lower_mode)
}

// `byte_replicable_value` lived here as a re-extraction of the
// memset byte from `HirArrayFillStmt.value`. Sema's
// `transforms::array_idioms` now stamps the byte directly on
// `HirArrayFillStmt.fill_byte`; codegen reads the field and the
// duplication is gone.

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
    lower_mode: ArrayBulkMode,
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
    // Sema picked the lowering shape : `Inline { bytes }` routes
    // through `@llvm.memcpy.inline` (LLVM lowers to a fixed
    // load+store sequence) ; `RuntimeIntrinsic` falls back to
    // `@llvm.memcpy` where LLVM's own heuristics pick the form.
    use super::super::optimization::intrinsics::memcpy_inline::emit_memcpy_inline;
    match lower_mode {
        ArrayBulkMode::Inline { bytes } => {
            emit_memcpy_inline(cg, dst_ptr, src_ptr, bytes as u64, align)?;
        }
        ArrayBulkMode::RuntimeIntrinsic => {
            cg.mcg
                .builder
                .build_memcpy(dst_ptr, align, src_ptr, align, total_bytes)?;
        }
    }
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
            lo_i64.get_sign_extended_constant(),
            count.get_sign_extended_constant(),
        ) {
            // Only fold a non-negative offset and a strictly-positive
            // count. A reversed literal range (`hi < lo`) yields a
            // negative count; reinterpreting it as `u64` would const-fold
            // a multi-exabyte `memset`. Degenerate ranges fall through to
            // the dynamic path instead.
            if lo_const >= 0 && count_const > 0 {
                let start = i64_ty.const_int((lo_const as u64).saturating_mul(s), false);
                let total = i64_ty.const_int((count_const as u64).saturating_mul(s), false);
                return Ok((start, total));
            }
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

fn is_zero_constant(v: IntValue) -> bool {
    if !v.is_const() {
        return false;
    }
    matches!(v.get_zero_extended_constant(), Some(0))
}

#[cfg(test)]
mod tests {

    use axle_diagnostics::Span;
    use axle_hir::{HirExpr, HirExprKind, HirNodeId, HirType};

    fn lit(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    #[test]
    fn non_replicable_i32_returns_none() {
        let e = lit(HirExprKind::IntLiteral(0x12345678), HirType::I32);
        assert_eq!(
            axle_hir::array_fill::extract_fill_byte(&e, &HirType::I32),
            None
        );
    }

    #[test]
    fn replicable_i32_returns_byte() {
        let e = lit(HirExprKind::IntLiteral(0x01010101), HirType::I32);
        assert_eq!(
            axle_hir::array_fill::extract_fill_byte(&e, &HirType::I32),
            Some(0x01)
        );
        let z = lit(HirExprKind::IntLiteral(0), HirType::I64);
        assert_eq!(
            axle_hir::array_fill::extract_fill_byte(&z, &HirType::I64),
            Some(0)
        );
        let neg1 = lit(HirExprKind::IntLiteral(-1), HirType::I8);
        assert_eq!(
            axle_hir::array_fill::extract_fill_byte(&neg1, &HirType::I8),
            Some(0xFF)
        );
    }

    #[test]
    fn bool_literal_is_replicable() {
        let t = lit(HirExprKind::BoolLiteral(true), HirType::Bool);
        assert_eq!(
            axle_hir::array_fill::extract_fill_byte(&t, &HirType::Bool),
            Some(1)
        );
        let f = lit(HirExprKind::BoolLiteral(false), HirType::Bool);
        assert_eq!(
            axle_hir::array_fill::extract_fill_byte(&f, &HirType::Bool),
            Some(0)
        );
    }

    #[test]
    fn null_literal_is_replicable_zero() {
        let n = lit(HirExprKind::NullLiteral, HirType::I64);
        assert_eq!(
            axle_hir::array_fill::extract_fill_byte(&n, &HirType::I64),
            Some(0)
        );
    }

    #[test]
    fn non_literal_expression_returns_none() {
        let local = lit(HirExprKind::Local(axle_hir::LocalId::new(0)), HirType::I32);
        assert_eq!(
            axle_hir::array_fill::extract_fill_byte(&local, &HirType::I32),
            None
        );
    }
}
