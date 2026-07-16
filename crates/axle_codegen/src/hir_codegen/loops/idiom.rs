//! Codegen for `HirStmtKind::ArrayFill` / `HirStmtKind::ArrayCopy` /
//! `HirStmtKind::ArrayMove`.
//!
//! These stmts are synthesised by sema's
//! `axle_sema::hir_builder::transforms::array_idioms` pass when the
//! body of a `for i of lo..hi` loop matches one of three shapes:
//!
//!   1. **Constant fill** — `arr[i] = byte_const`. Lowered here to
//!      `@llvm.memset(arr + lo, byte, (hi - lo) * sizeof(elem))`.
//!   2. **Element copy** — `dst[i] = src[i]` (distinct buffers).
//!      Lowered here to
//!      `@llvm.memcpy(dst + lo, src + lo, (hi - lo) * sizeof(elem))`.
//!   3. **Same-array affine shift** — `a[i + d] = a[i + s]` with
//!      `d < s`. Lowered here to `@llvm.memmove`, since the two
//!      offsets address the same buffer at potentially overlapping
//!      ranges (LLVM has no `.inline` variant for `memmove`, so this
//!      always routes through the runtime intrinsic).
//!
//! The match / soundness gates live in sema (see the rewriter for
//! the full list); codegen only emits the intrinsic and never inspects
//! loop bodies for idioms.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::aggregates::array;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::expect_int;
use axle_hir::{
    ArrayBulkMode, FillByte, HirArrayCopyStmt, HirArrayFillStmt, HirArrayMoveStmt, HirExpr,
    HirRangeBinary, HirType,
};
use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};

/// Entry point for `HirStmtKind::ArrayFill`. Sema's `array_idioms`
/// settled the memset byte at synthesis time and stamped it on
/// `af.fill_byte`; codegen reads the field directly instead of
/// re-deriving it (CONV-001).
///
/// [`FillByte::Const`] passes a constant `i8` straight to the memset.
/// [`FillByte::Runtime`] — reserved for a single-byte element — lowers
/// the carried expression once and normalises it to the `i8` memset
/// operand (a `bool`/`i1` value zero-extends; an `i8` is used as-is).
pub(in crate::hir_codegen) fn lower_array_fill<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    af: &HirArrayFillStmt,
) -> Result<(), CodegenError> {
    let byte = match &af.fill_byte {
        FillByte::Const(b) => cg.context.i8_type().const_int(*b as u64, false),
        FillByte::Runtime(expr) => {
            let raw = cg.lower_int(expr)?;
            cg.ir()
                .int_z_extend_or_bit_cast(raw, cg.context.i8_type(), labels::LL_ZEXT)?
        }
    };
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

/// Entry point for `HirStmtKind::ArrayMove`. Sema's `array_idioms`
/// recognises this shape only for a same-array affine index shift
/// (`a[i + dst_offset] = a[i + src_offset]`, `dst_offset < src_offset`)
/// — the direction under which the loop's sequential semantics is
/// provably equivalent to `@llvm.memmove`. `dst` and `src` are
/// guaranteed to denote the identical buffer, so the backing pointer
/// is resolved from each receiver independently and offset twice; both
/// resolutions read the same underlying local, so they always yield
/// the same runtime address even when their SSA values differ.
pub(in crate::hir_codegen) fn lower_array_move<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    am: &HirArrayMoveStmt,
) -> Result<(), CodegenError> {
    if !am.dst.ty.is_pointer_like() || !am.src.ty.is_pointer_like() {
        return Err(internal_err(msg::ARRAY_MOVE_NON_POINTER_RECEIVER));
    }
    let storage_ty = cg.mcg.type_mapper.array_elem_storage_type(&am.elem_ty)?;
    let elem_size = storage_ty
        .size_of()
        .ok_or_else(|| internal_err(msg::MEMMOVE_IDIOM_UNSIZED))?;
    // Same natural-alignment logic as `emit_memset_for_range` — both
    // sides carry the same element type so a single align value
    // applies to both the destination and source pointers.
    let align = array::scalar_align_bytes(storage_ty);

    let dst_buffer = resolve_array_buffer_ptr(cg, &am.dst)?;
    let src_buffer = resolve_array_buffer_ptr(cg, &am.src)?;

    // `range.lo` / `range.hi` are lowered exactly once and shared by
    // both offset computations below — an ArrayMove's `dst`/`src` are
    // the same buffer, so evaluating the bounds twice would double
    // any (hoisted, but not necessarily side-effect-free) expression
    // the original loop header only ran once.
    let (lo_i64, count) = lower_range_bounds(cg, &am.range)?;
    let total_bytes = cg
        .mcg
        .builder
        .build_int_mul(count, elem_size, labels::LL_ARR_FILL_BYTES)?;
    let dst_start_bytes = offset_bytes_from_lo(cg, lo_i64, elem_size, storage_ty, am.dst_offset)?;
    let src_start_bytes = offset_bytes_from_lo(cg, lo_i64, elem_size, storage_ty, am.src_offset)?;

    let dst_ptr = offset_buffer(cg, dst_buffer, dst_start_bytes)?;
    let src_ptr = offset_buffer(cg, src_buffer, src_start_bytes)?;
    cg.ir()
        .memmove(dst_ptr, align, src_ptr, align, total_bytes)?;
    cg.invalidate_loads_through_buffer();
    Ok(())
}

/// Lower `range.lo` / `range.hi` to the `i64` induction start and
/// (non-negative-clamped) element count, evaluated exactly once. The
/// `ArrayMove` lowerer shares this between its destination and source
/// offset computations instead of re-lowering the bounds per side —
/// see [`compute_byte_extent`] for the sibling used by the single-side
/// `memset`/`memcpy` lowerers, kept separate so this addition never
/// touches their already-established single-evaluation contract.
fn lower_range_bounds<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    range: &HirRangeBinary,
) -> Result<(IntValue<'ctx>, IntValue<'ctx>), CodegenError> {
    let i64_ty = cg.context.i64_type();
    let lo_v = cg.lower_int(&range.lo)?;
    let hi_v = cg.lower_int(&range.hi)?;
    let lo_i64 = cg
        .ir()
        .int_s_extend_or_bit_cast(lo_v, i64_ty, labels::LL_ARR_FILL_COUNT_I64)?;
    let hi_i64 = cg
        .ir()
        .int_s_extend_or_bit_cast(hi_v, i64_ty, labels::LL_ARR_FILL_COUNT_I64)?;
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
    let count = clamp_count_nonneg(cg, count)?;
    Ok((lo_i64, count))
}

/// `(lo_i64 + index_offset) * elem_size`, constant-folded when both
/// the shifted start and the element size are statically known.
/// Mirrors the start-offset half of [`compute_byte_extent`], extended
/// with the compile-time `index_offset` an `ArrayMove` settles on
/// `dst_offset` / `src_offset`.
fn offset_bytes_from_lo<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    lo_i64: IntValue<'ctx>,
    elem_size: IntValue<'ctx>,
    elem_storage_ty: inkwell::types::BasicTypeEnum<'ctx>,
    index_offset: i64,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let offset_const = i64_ty.const_int(index_offset as u64, true);
    let shifted_lo =
        cg.mcg
            .builder
            .build_int_add(lo_i64, offset_const, labels::LL_ARR_FILL_COUNT_I64)?;
    if let Some(s) = array::static_size_bytes(elem_storage_ty) {
        // Only fold a non-negative shifted start — a shift that pushes
        // the range below zero (an out-of-bounds source loop to begin
        // with) falls through to the dynamic multiply instead of
        // const-folding a huge unsigned offset.
        if let Some(lo_const) = shifted_lo.get_sign_extended_constant() {
            if lo_const >= 0 {
                return Ok(i64_ty.const_int((lo_const as u64).saturating_mul(s), false));
            }
        }
    }
    Ok(cg
        .mcg
        .builder
        .build_int_mul(shifted_lo, elem_size, labels::LL_ARR_FILL_BYTES)?)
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
    let align = array::scalar_align_bytes(storage_ty);

    let (start_offset_bytes, total_bytes) = compute_byte_extent(cg, range, elem_size, storage_ty)?;
    let dst = offset_buffer(cg, buffer, start_offset_bytes)?;
    cg.ir().memset(dst, align, byte, total_bytes)?;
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
    let align = array::scalar_align_bytes(storage_ty);
    let dst_buffer = resolve_array_buffer_ptr(cg, dst_recv)?;
    let src_buffer = resolve_array_buffer_ptr(cg, src_recv)?;
    if is_same_buffer(dst_buffer, src_buffer) {
        // Source and destination resolve to the same SSA buffer:
        // `arr[i] = arr[i]` is a no-op, but `llvm.memcpy` over an
        // overlapping range is UB. Emit nothing.
        return Ok(());
    }

    let (start_offset_bytes, total_bytes) = compute_byte_extent(cg, range, elem_size, storage_ty)?;
    let dst_ptr = offset_buffer(cg, dst_buffer, start_offset_bytes)?;
    let src_ptr = offset_buffer(cg, src_buffer, start_offset_bytes)?;
    // Sema picked the lowering shape : `Inline { bytes }` routes
    // through `@llvm.memcpy.inline` (LLVM lowers to a fixed
    // load+store sequence) ; `RuntimeIntrinsic` falls back to
    // `@llvm.memcpy` where LLVM's own heuristics pick the form.
    use crate::hir_codegen::optimization::intrinsics::memcpy_inline::emit_memcpy_inline;
    match lower_mode {
        ArrayBulkMode::Inline { bytes } => {
            emit_memcpy_inline(cg, dst_ptr, src_ptr, bytes as u64, align)?;
        }
        ArrayBulkMode::RuntimeIntrinsic => {
            cg.ir()
                .memcpy(dst_ptr, align, src_ptr, align, total_bytes)?;
        }
    }
    cg.invalidate_loads_through_buffer();
    Ok(())
}

/// Advance a byte-addressed buffer by `start_offset_bytes`. A zero
/// constant offset (the `lo == 0` common case) returns the buffer
/// unchanged so no redundant GEP is emitted.
fn offset_buffer<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    buffer: PointerValue<'ctx>,
    start_offset_bytes: IntValue<'ctx>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    if is_zero_constant(start_offset_bytes) {
        return Ok(buffer);
    }
    let i8_ty = cg.context.i8_type();
    // SAFETY: the offset stays within the array allocation — sema's
    // `array_idioms` only rewrites loops whose bounds are in range, and
    // `compute_byte_extent` clamps a reversed range to a zero length.
    let gep = unsafe {
        cg.mcg.builder.build_in_bounds_gep(
            i8_ty,
            buffer,
            &[start_offset_bytes],
            labels::LL_INDEX_GEP,
        )?
    };
    Ok(gep)
}

fn is_same_buffer<'ctx>(a: PointerValue<'ctx>, b: PointerValue<'ctx>) -> bool {
    use inkwell::values::AsValueRef;
    a.as_value_ref() == b.as_value_ref()
}

fn resolve_array_buffer_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
) -> Result<PointerValue<'ctx>, CodegenError> {
    match crate::hir_codegen::mem::receiver_base_ptr(cg, receiver, labels::LL_ARR_TMP) {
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
    let lo_v = cg.lower_int(&range.lo)?;
    let hi_v = cg.lower_int(&range.hi)?;
    let lo_i64 = cg
        .ir()
        .int_s_extend_or_bit_cast(lo_v, i64_ty, labels::LL_ARR_FILL_COUNT_I64)?;
    let hi_i64 = cg
        .ir()
        .int_s_extend_or_bit_cast(hi_v, i64_ty, labels::LL_ARR_FILL_COUNT_I64)?;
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
    // A reversed dynamic range (`hi < lo`) makes the original
    // `for i of lo..hi` loop run **zero** iterations. The idiom
    // rewrite turns that into a length computation: a negative
    // `count`, taken as the `i64` length of `@llvm.memset` /
    // `@llvm.memcpy`, is reinterpreted by LLVM as a multi-exabyte
    // unsigned span → out-of-bounds write. Clamp the count to be
    // non-negative so a degenerate range lowers to a zero-length
    // (no-op) bulk op, preserving the loop's zero-iteration
    // semantics. The const-fold branch below already rejects
    // `count_const <= 0`; this guards the runtime-bounds path that
    // sema's `array_idioms` does not gate.
    let count = clamp_count_nonneg(cg, count)?;
    if let Some(s) = array::static_size_bytes(elem_storage_ty) {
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

/// Clamp a signed `i64` element count to `max(count, 0)` so a
/// reversed dynamic range produces a zero-length bulk op rather than a
/// huge-unsigned out-of-bounds span. Emits `select (count s>= 0),
/// count, 0`. A statically-known non-negative count folds away under
/// `instcombine`; the const-fold path in `compute_byte_extent` never
/// reaches here.
fn clamp_count_nonneg<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    count: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let zero = i64_ty.const_zero();
    let is_nonneg = cg.ir().int_compare(
        inkwell::IntPredicate::SGE,
        count,
        zero,
        labels::LL_ARR_FILL_COUNT_I64,
    )?;
    let clamped =
        cg.mcg
            .builder
            .build_select(is_nonneg, count, zero, labels::LL_ARR_FILL_COUNT_I64)?;
    Ok(expect_int(clamped, "count-clamp select yields an integer")?)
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

    /// A reversed *dynamic* range (`hi < lo` at runtime) must lower to a
    /// non-negative memset length: the original `for i of lo..hi` loop
    /// runs zero iterations, so the idiom must too. The codegen clamp
    /// emits a `select` to floor the count at 0 — assert it appears in
    /// the IR so a regression (raw negative count → exabyte memset →
    /// OOB write) is caught at the IR level.
    #[test]
    fn array_fill_dynamic_range_clamps_count_to_nonneg() {
        use crate::hir_codegen::compile_hir_to_module;
        use axle_hir::{
            FillByte, HirArrayFillStmt, HirFunction, HirParameter, HirProgram, HirRangeBinary,
            HirStmt, HirStmtKind, ParamId,
        };
        use inkwell::context::Context;

        let span = Span::dummy();
        let mk_expr = |kind, ty| HirExpr::new(HirNodeId::new(0), span, ty, kind);

        // `fn f(arr : own<i32>, lo : i32, hi : i32)` — dst is a
        // pointer-like param, both range bounds are params so the
        // const-fold path is bypassed and the dynamic clamp fires.
        let arr_ty = HirType::HeapOwned(Box::new(HirType::I32));
        let param = |id, name: &str, ty| HirParameter {
            id,
            name: name.into(),
            ty,
            ownership: axle_common::OwnershipKind::Borrowed,
            span,
            ..Default::default()
        };
        let fill = HirArrayFillStmt {
            dst: mk_expr(HirExprKind::Param(ParamId::new(0)), arr_ty.clone()),
            elem_ty: HirType::I32,
            range: HirRangeBinary {
                inclusive: false,
                lo: Box::new(mk_expr(HirExprKind::Param(ParamId::new(1)), HirType::I32)),
                hi: Box::new(mk_expr(HirExprKind::Param(ParamId::new(2)), HirType::I32)),
                signedness: axle_hir::RangeSignedness::default(),
            },
            value: mk_expr(HirExprKind::IntLiteral(0), HirType::I32),
            fill_byte: FillByte::Const(0),
        };
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            params: vec![
                param(ParamId::new(0), "arr", arr_ty),
                param(ParamId::new(1), "lo", HirType::I32),
                param(ParamId::new(2), "hi", HirType::I32),
            ],
            body: axle_hir::HirBlock::new(
                vec![HirStmt::new(HirStmtKind::ArrayFill(fill), span)],
                span,
            ),
            ..Default::default()
        };

        let ctx = Context::create();
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let m = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        m.verify().expect("valid IR");
        let ir = m.print_to_string().to_string();
        assert!(
            ir.contains("select"),
            "dynamic-range array fill must clamp the count with a `select`; IR:\n{ir}"
        );
        assert!(
            ir.contains("memset"),
            "array fill must still emit a memset; IR:\n{ir}"
        );
    }

    /// A `FillByte::Runtime` over an `i8` buffer lowers to a memset whose
    /// byte operand is the (once-evaluated) runtime value, not a
    /// constant — the single-byte fast path for a non-literal fill.
    #[test]
    fn array_fill_runtime_byte_lowers_to_memset() {
        use crate::hir_codegen::compile_hir_to_module;
        use axle_hir::{
            FillByte, HirArrayFillStmt, HirFunction, HirParameter, HirProgram, HirRangeBinary,
            HirStmt, HirStmtKind, ParamId,
        };
        use inkwell::context::Context;

        let span = Span::dummy();
        let mk_expr = |kind, ty| HirExpr::new(HirNodeId::new(0), span, ty, kind);

        // `fn f(arr : own<i8>, b : i8)` — the fill byte is the runtime
        // parameter `b`, replicated across a static `0..8` range.
        let arr_ty = HirType::HeapOwned(Box::new(HirType::I8));
        let param = |id, name: &str, ty| HirParameter {
            id,
            name: name.into(),
            ty,
            ownership: axle_common::OwnershipKind::Borrowed,
            span,
            ..Default::default()
        };
        let byte_val = mk_expr(HirExprKind::Param(ParamId::new(1)), HirType::I8);
        let fill = HirArrayFillStmt {
            dst: mk_expr(HirExprKind::Param(ParamId::new(0)), arr_ty.clone()),
            elem_ty: HirType::I8,
            range: HirRangeBinary {
                inclusive: false,
                lo: Box::new(mk_expr(HirExprKind::IntLiteral(0), HirType::I64)),
                hi: Box::new(mk_expr(HirExprKind::IntLiteral(8), HirType::I64)),
                signedness: axle_hir::RangeSignedness::default(),
            },
            value: byte_val.clone(),
            fill_byte: FillByte::Runtime(byte_val),
        };
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            params: vec![
                param(ParamId::new(0), "arr", arr_ty),
                param(ParamId::new(1), "b", HirType::I8),
            ],
            body: axle_hir::HirBlock::new(
                vec![HirStmt::new(HirStmtKind::ArrayFill(fill), span)],
                span,
            ),
            ..Default::default()
        };

        let ctx = Context::create();
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let m = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        m.verify().expect("valid IR");
        let ir = m.print_to_string().to_string();
        assert!(
            ir.contains("memset"),
            "runtime-byte array fill must emit a memset; IR:\n{ir}"
        );
    }

    /// A same-array affine shift (`dst_offset=0 < src_offset=1`, the
    /// sound shift-left direction) lowers to a single `@llvm.memmove`
    /// call with no surviving scalar loop — the whole point of the
    /// idiom is that codegen never emits a conditional branch for it.
    #[test]
    fn array_move_shift_left_lowers_to_memmove_no_loop() {
        use crate::hir_codegen::compile_hir_to_module;
        use axle_hir::{
            HirArrayMoveStmt, HirFunction, HirParameter, HirProgram, HirRangeBinary, HirStmt,
            HirStmtKind, ParamId,
        };
        use inkwell::context::Context;

        let span = Span::dummy();
        let mk_expr = |kind, ty| HirExpr::new(HirNodeId::new(0), span, ty, kind);

        // `fn f(arr : own<i32>)` — a single `ArrayMove` statement, no
        // surrounding loop, so any `br` in the emitted IR would signal
        // a regression (a scalar loop surviving the idiom rewrite).
        let arr_ty = HirType::HeapOwned(Box::new(HirType::I32));
        let param = |id, name: &str, ty| HirParameter {
            id,
            name: name.into(),
            ty,
            ownership: axle_common::OwnershipKind::Borrowed,
            span,
            ..Default::default()
        };
        let arr_param = mk_expr(HirExprKind::Param(ParamId::new(0)), arr_ty.clone());
        let mv = HirArrayMoveStmt {
            dst: arr_param.clone(),
            src: arr_param,
            elem_ty: HirType::I32,
            range: HirRangeBinary {
                inclusive: false,
                lo: Box::new(mk_expr(HirExprKind::IntLiteral(0), HirType::I64)),
                hi: Box::new(mk_expr(HirExprKind::IntLiteral(7), HirType::I64)),
                signedness: axle_hir::RangeSignedness::default(),
            },
            dst_offset: 0,
            src_offset: 1,
        };
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            params: vec![param(ParamId::new(0), "arr", arr_ty)],
            body: axle_hir::HirBlock::new(
                vec![HirStmt::new(HirStmtKind::ArrayMove(mv), span)],
                span,
            ),
            ..Default::default()
        };

        let ctx = Context::create();
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let m = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        m.verify().expect("valid IR");
        let ir = m.print_to_string().to_string();
        assert!(
            ir.contains("memmove"),
            "a same-array affine shift must emit an @llvm.memmove call; IR:\n{ir}"
        );
        assert!(
            !ir.contains("br i1"),
            "the memmove idiom must not leave a conditional-branch loop behind; IR:\n{ir}"
        );
    }
}
