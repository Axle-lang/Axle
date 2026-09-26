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

use axle_common::IntBits;
use axle_hir::{
    ArrayBulkMode, BulkBounds, FillByte, HirArrayCopyStmt, HirArrayFillStmt, HirArrayMoveStmt,
    HirExpr, HirRangeBinary, HirType,
};

use axle_codegen_kernel::caches::SsaIdentity;
use axle_codegen_kernel::compare::{IntCmp, OrderRel, Signedness};
use axle_codegen_kernel::ir::{Int, Pointer};

use super::bulk_bounds::{self, BulkSide};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::aggregates::array;
use crate::hir_codegen::{mem, ProgramCodegen};
use crate::labels;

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
        FillByte::Const(b) => cg
            .ir()
            .const_exact(cg.types().int(IntBits::B8), i128::from(*b))?,
        FillByte::Runtime(expr) => {
            let raw = cg.lower_int(expr)?;
            cg.ir().int_widen(
                raw,
                cg.types().int(IntBits::B8),
                Signedness::Unsigned,
                labels::LL_ZEXT,
            )?
        }
    };
    emit_memset_for_range(cg, &af.dst, &af.range, &af.elem_ty, byte)
}

/// Entry point for `HirStmtKind::ArrayCopy`. Sema guarantees both
/// receivers are indexable buffers and share the same element type. The
/// same-SSA-pointer guard remains here as a defensive check — sema
/// can only filter on textual identity, not LLVM SSA identity. A
/// [`BulkBounds::Checked`] copy traps before copying when its range
/// passes either buffer ([`bulk_bounds::trap_outside`]).
pub(in crate::hir_codegen) fn lower_array_copy<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ac: &HirArrayCopyStmt,
) -> Result<(), CodegenError> {
    if ac.dst.ty.peel_indexable().is_none() || ac.src.ty.peel_indexable().is_none() {
        return Err(internal_err(msg::ARRAY_COPY_NON_INDEXABLE_RECEIVER));
    }
    emit_memcpy_for_range(cg, ac)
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
    let elem_size = cg
        .ir()
        .type_size_i64(storage_ty, labels::LL_ELEM_SIZE)
        .map_err(|_| internal_err(msg::MEMMOVE_IDIOM_UNSIZED))?;
    // Same natural-alignment logic as `emit_memset_for_range` — both
    // sides carry the same element type so a single align value
    // applies to both the destination and source pointers.
    let align = array::elem_align_bytes(cg, &am.elem_ty);

    let dst_buffer = resolve_array_buffer_ptr(cg, &am.dst)?;
    let src_buffer = resolve_array_buffer_ptr(cg, &am.src)?;

    // `range.lo` / `range.hi` are lowered exactly once and shared by
    // both offset computations below — an ArrayMove's `dst`/`src` are
    // the same buffer, so evaluating the bounds twice would double
    // any (hoisted, but not necessarily side-effect-free) expression
    // the original loop header only ran once.
    let (lo_i64, count) = lower_range_bounds(cg, &am.range)?;
    let total_bytes = cg
        .ir()
        .int_mul(count, elem_size, labels::LL_ARR_FILL_BYTES)?;
    let dst_start_bytes = offset_bytes_from_lo(cg, lo_i64, elem_size, &am.elem_ty, am.dst_offset)?;
    let src_start_bytes = offset_bytes_from_lo(cg, lo_i64, elem_size, &am.elem_ty, am.src_offset)?;

    let dst_ptr = offset_buffer(cg, dst_buffer, dst_start_bytes)?;
    let src_ptr = offset_buffer(cg, src_buffer, src_start_bytes)?;
    cg.memmove_buffer(dst_ptr, align, src_ptr, align, total_bytes)?;
    Ok(())
}

/// Lower `range.lo` / `range.hi` to the `i64` induction start and the
/// non-negative-clamped element count — the one door every bulk lowerer in
/// this file takes, `ArrayMove` for both of its sides and
/// [`scale_extent`] for the single-side `memset` / `memcpy`.
///
/// One door because each bound is lowered **exactly once**: a bound is an
/// arbitrary expression the original `for i of lo..hi` header evaluated once,
/// and a second evaluation both repeats its side effects and can answer a
/// different number — which here is the length operand of an `@llvm.memset` /
/// `@llvm.memcpy` over a buffer sized from the first answer.
///
/// The count is clamped to `max(count, 0)`. A reversed dynamic range
/// (`hi < lo`) runs the original loop **zero** times; as a length it would be
/// a negative `i64`, which LLVM reads as a multi-exabyte unsigned span — an
/// out-of-bounds write where the loop wrote nothing. Sema's `array_idioms`
/// does not gate the runtime-bounds case, so the clamp is what preserves the
/// zero-iteration reading.
fn lower_range_bounds<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    range: &HirRangeBinary,
) -> Result<(Int<'ctx>, Int<'ctx>), CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let lo_v = cg.lower_int(&range.lo)?;
    let hi_v = cg.lower_int(&range.hi)?;
    let lo_i64 = cg.ir().int_widen(
        lo_v,
        i64_ty,
        Signedness::Signed,
        labels::LL_ARR_FILL_COUNT_I64,
    )?;
    let hi_i64 = cg.ir().int_widen(
        hi_v,
        i64_ty,
        Signedness::Signed,
        labels::LL_ARR_FILL_COUNT_I64,
    )?;
    let count = cg
        .ir()
        .int_sub(hi_i64, lo_i64, labels::LL_ARR_FILL_COUNT_I64)?;
    let count = if range.inclusive {
        let one = cg.ir().const_exact(i64_ty, 1)?;
        cg.ir().int_add(count, one, labels::LL_ARR_FILL_COUNT_I64)?
    } else {
        count
    };
    let count = clamp_count_nonneg(cg, count)?;
    Ok((lo_i64, count))
}

/// `(lo_i64 + index_offset) * elem_size`, constant-folded when both
/// the shifted start and the element size are statically known.
/// Mirrors the start-offset half of [`scale_extent`], extended
/// with the compile-time `index_offset` an `ArrayMove` settles on
/// `dst_offset` / `src_offset`.
fn offset_bytes_from_lo<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    lo_i64: Int<'ctx>,
    elem_size: Int<'ctx>,
    elem: &HirType,
    index_offset: i64,
) -> Result<Int<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let offset_const = cg.ir().const_exact(i64_ty, i128::from(index_offset))?;
    let shifted_lo = cg
        .ir()
        .int_add(lo_i64, offset_const, labels::LL_ARR_FILL_COUNT_I64)?;
    if let Some(s) = array::elem_size_bytes(cg, elem) {
        // Only fold a non-negative shifted start — a shift that pushes
        // the range below zero (an out-of-bounds source loop to begin
        // with) falls through to the dynamic multiply instead of
        // const-folding a huge unsigned offset.
        if let Some(lo_const) = shifted_lo.sign_extended() {
            if lo_const >= 0 {
                return Ok(cg
                    .ir()
                    .const_exact(i64_ty, i128::from((lo_const as u64).saturating_mul(s)))?);
            }
        }
    }
    Ok(cg
        .ir()
        .int_mul(shifted_lo, elem_size, labels::LL_ARR_FILL_BYTES)?)
}

fn emit_memset_for_range<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    range: &HirRangeBinary,
    elem_hir: &HirType,
    byte: Int<'ctx>,
) -> Result<(), CodegenError> {
    let storage_ty = cg.mcg.type_mapper.array_elem_storage_type(elem_hir)?;
    let elem_size = cg
        .ir()
        .type_size_i64(storage_ty, labels::LL_ELEM_SIZE)
        .map_err(|_| internal_err(msg::MEMSET_IDIOM_UNSIZED))?;
    let buffer = resolve_array_buffer_ptr(cg, receiver)?;
    // Buffer is a typed array of `storage_ty` — its natural alignment
    // is the element's byte size for primitive scalars (i32 → 4,
    // i64 → 8, f64 → 8, …). Pass that through so LLVM can widen
    // the lowered memset to vector stores ; aggregates fall back to 1.
    let align = array::elem_align_bytes(cg, elem_hir);

    let (lo_i64, count) = lower_range_bounds(cg, range)?;
    let (start_offset_bytes, total_bytes) = scale_extent(cg, lo_i64, count, elem_size, elem_hir)?;
    let dst = offset_buffer(cg, buffer, start_offset_bytes)?;
    cg.memset_buffer(dst, align, byte, total_bytes)?;
    Ok(())
}

fn emit_memcpy_for_range<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ac: &HirArrayCopyStmt,
) -> Result<(), CodegenError> {
    let storage_ty = cg.mcg.type_mapper.array_elem_storage_type(&ac.elem_ty)?;
    let elem_size = cg
        .ir()
        .type_size_i64(storage_ty, labels::LL_ELEM_SIZE)
        .map_err(|_| internal_err(msg::MEMCPY_IDIOM_UNSIZED))?;
    // Same natural-alignment logic as `emit_memset_for_range` —
    // both arrays carry the same element type so a single align
    // value applies to both `dst` and `src`.
    let align = array::elem_align_bytes(cg, &ac.elem_ty);
    let dst_buffer = resolve_array_buffer_ptr(cg, &ac.dst)?;
    let src_buffer = resolve_array_buffer_ptr(cg, &ac.src)?;
    if is_same_buffer(dst_buffer, src_buffer) {
        // Source and destination resolve to the same SSA buffer:
        // `arr[i] = arr[i]` is a no-op, but `llvm.memcpy` over an
        // overlapping range is UB. Emit nothing.
        return Ok(());
    }

    let (lo_i64, count) = lower_range_bounds(cg, &ac.range)?;
    if let BulkBounds::Checked { dst_len, src_len } = ac.bounds {
        let dst = BulkSide {
            receiver: &ac.dst,
            len: dst_len,
        };
        let src = BulkSide {
            receiver: &ac.src,
            len: src_len,
        };
        bulk_bounds::trap_outside(cg, lo_i64, count, dst, src)?;
    }
    let (start_offset_bytes, total_bytes) =
        scale_extent(cg, lo_i64, count, elem_size, &ac.elem_ty)?;
    let dst_ptr = offset_buffer(cg, dst_buffer, start_offset_bytes)?;
    let src_ptr = offset_buffer(cg, src_buffer, start_offset_bytes)?;
    // Sema picked the lowering shape : `Inline { bytes }` routes
    // through `@llvm.memcpy.inline` (LLVM lowers to a fixed
    // load+store sequence) ; `RuntimeIntrinsic` falls back to
    // `@llvm.memcpy` where LLVM's own heuristics pick the form.
    use crate::hir_codegen::optimization::intrinsics::memcpy_inline::emit_memcpy_inline;

    match ac.lower_mode {
        ArrayBulkMode::Inline { bytes } => {
            emit_memcpy_inline(cg, dst_ptr, src_ptr, bytes as u64, align)?;
        }
        ArrayBulkMode::RuntimeIntrinsic => {
            cg.memcpy_buffer(dst_ptr, align, src_ptr, align, total_bytes)?;
        }
    }
    Ok(())
}

/// Advance a byte-addressed buffer by `start_offset_bytes`. A zero
/// constant offset (the `lo == 0` common case) returns the buffer
/// unchanged so no redundant GEP is emitted.
fn offset_buffer<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    buffer: Pointer<'ctx>,
    start_offset_bytes: Int<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    if is_zero_constant(start_offset_bytes) {
        return Ok(buffer);
    }
    // SAFETY: the offset stays within the array allocation. Sema's
    // `array_idioms` emits an `ArrayFill`/`ArrayCopy`/`ArrayMove` only when
    // it has proven the loop's `[lo, hi)` span lies within the buffer's
    // element count (`recognise::range_within_buffer` /
    // `array_move::shifted_span_within_buffer`, reading the declared
    // `static_buf_count`), or — for a `BulkBounds::Checked` copy — after
    // `bulk_bounds::trap_outside` stopped the program on a span past either
    // buffer; an unproven span keeps the guarded scalar loop upstream and
    // never reaches here. `lower_range_bounds` additionally clamps a
    // reversed range to a zero length.
    let gep = unsafe {
        cg.ir()
            .byte_gep(buffer, start_offset_bytes, labels::LL_INDEX_GEP)?
    };
    Ok(gep)
}

fn is_same_buffer<'ctx>(a: Pointer<'ctx>, b: Pointer<'ctx>) -> bool {
    a.ssa_id() == b.ssa_id()
}

/// The element-0 pointer of a bulk operation's array receiver.
///
/// One call, and its refusal is propagated rather than retried: the shared
/// resolver lowers the receiver itself before it can refuse, so a second
/// attempt would evaluate that expression twice — and an idiom's receiver is
/// an expression the rewritten `for i of lo..hi` loop evaluated once. It would
/// also answer nothing new, since the same lowering yields the same value,
/// while replacing a refusal that names the type with one that does not.
fn resolve_array_buffer_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
) -> Result<Pointer<'ctx>, CodegenError> {
    mem::receiver_base_ptr(cg, receiver, labels::LL_ARR_TMP)
}

/// The `(start offset, total length)` byte pair a single-side `memset` /
/// `memcpy` takes: [`lower_range_bounds`]'s element pair scaled by the element
/// width.
///
/// The scaling is const-folded when both the start and the count are known and
/// the element carries a static width; otherwise both become real multiplies.
/// The bounds themselves are not computed here — they come through the one
/// door, so this side and `ArrayMove`'s cannot evaluate a bound a different
/// number of times, and a checked copy tests the same values it copies.
fn scale_extent<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    lo_i64: Int<'ctx>,
    count: Int<'ctx>,
    elem_size: Int<'ctx>,
    elem: &HirType,
) -> Result<(Int<'ctx>, Int<'ctx>), CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    if let Some(s) = array::elem_size_bytes(cg, elem) {
        if let (Some(lo_const), Some(count_const)) = (lo_i64.sign_extended(), count.sign_extended())
        {
            // Only fold a non-negative offset and a strictly-positive
            // count. A reversed literal range (`hi < lo`) yields a
            // negative count; reinterpreting it as `u64` would const-fold
            // a multi-exabyte `memset`. Degenerate ranges fall through to
            // the dynamic path instead.
            if lo_const >= 0 && count_const > 0 {
                let start = cg
                    .ir()
                    .const_exact(i64_ty, i128::from((lo_const as u64).saturating_mul(s)))?;
                let total = cg
                    .ir()
                    .const_exact(i64_ty, i128::from((count_const as u64).saturating_mul(s)))?;
                return Ok((start, total));
            }
        }
    }
    let start_offset_bytes = cg
        .ir()
        .int_mul(lo_i64, elem_size, labels::LL_ARR_FILL_BYTES)?;
    let total_bytes = cg
        .ir()
        .int_mul(count, elem_size, labels::LL_ARR_FILL_BYTES)?;
    Ok((start_offset_bytes, total_bytes))
}

/// Clamp a signed `i64` element count to `max(count, 0)` so a
/// reversed dynamic range produces a zero-length bulk op rather than a
/// huge-unsigned out-of-bounds span. Emits `select (count s>= 0),
/// count, 0`.
///
/// A constant count keeps its constancy across this: the compare and the
/// select both fold at assembly time, so a caller reading the clamped count
/// back with `sign_extended` still sees a number.
fn clamp_count_nonneg<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    count: Int<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let zero = i64_ty.const_zero();
    let is_nonneg = cg.ir().int_compare(
        IntCmp::signed(OrderRel::Ge),
        count,
        zero,
        labels::LL_ARR_FILL_COUNT_I64,
    )?;
    Ok(cg
        .ir()
        .select(is_nonneg, count, zero, labels::LL_ARR_FILL_COUNT_I64)?)
}

fn is_zero_constant(v: Int) -> bool {
    if !v.is_const() {
        return false;
    }
    matches!(v.zero_extended(), Some(0))
}

#[cfg(test)]
mod tests {
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{
        array_fill, HirBlock, HirExpr, HirExprKind, HirNodeId, HirType, LocalId, RangeSignedness,
    };

    use axle_codegen_kernel::ir::Context;

    use crate::hir_codegen::compile_hir_to_module;

    fn lit(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    #[test]
    fn non_replicable_i32_returns_none() {
        let e = lit(HirExprKind::IntLiteral(0x12345678), HirType::I32);
        assert_eq!(array_fill::extract_fill_byte(&e, &HirType::I32), None);
    }

    #[test]
    fn replicable_i32_returns_byte() {
        let e = lit(HirExprKind::IntLiteral(0x01010101), HirType::I32);
        assert_eq!(array_fill::extract_fill_byte(&e, &HirType::I32), Some(0x01));
        let z = lit(HirExprKind::IntLiteral(0), HirType::I64);
        assert_eq!(array_fill::extract_fill_byte(&z, &HirType::I64), Some(0));
        let neg1 = lit(HirExprKind::IntLiteral(-1), HirType::I8);
        assert_eq!(
            array_fill::extract_fill_byte(&neg1, &HirType::I8),
            Some(0xFF)
        );
    }

    #[test]
    fn bool_literal_is_replicable() {
        let t = lit(HirExprKind::BoolLiteral(true), HirType::Bool);
        assert_eq!(array_fill::extract_fill_byte(&t, &HirType::Bool), Some(1));
        let f = lit(HirExprKind::BoolLiteral(false), HirType::Bool);
        assert_eq!(array_fill::extract_fill_byte(&f, &HirType::Bool), Some(0));
    }

    #[test]
    fn null_literal_is_replicable_zero() {
        let n = lit(HirExprKind::NullLiteral, HirType::I64);
        assert_eq!(array_fill::extract_fill_byte(&n, &HirType::I64), Some(0));
    }

    #[test]
    fn non_literal_expression_returns_none() {
        let local = lit(HirExprKind::Local(LocalId::new(0)), HirType::I32);
        assert_eq!(array_fill::extract_fill_byte(&local, &HirType::I32), None);
    }

    /// A reversed *dynamic* range (`hi < lo` at runtime) must lower to a
    /// non-negative memset length: the original `for i of lo..hi` loop
    /// runs zero iterations, so the idiom must too. The codegen clamp
    /// emits a `select` to floor the count at 0 — assert it appears in
    /// the IR so a regression (raw negative count → exabyte memset →
    /// OOB write) is caught at the IR level.
    #[test]
    fn array_fill_dynamic_range_clamps_count_to_nonneg() {
        use axle_hir::{
            FillByte, HirArrayFillStmt, HirFunction, HirParameter, HirProgram, HirRangeBinary,
            HirStmt, HirStmtKind, ParamId,
        };

        use axle_codegen_kernel::ir::Context;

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
            ownership: OwnershipKind::Borrowed,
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
                signedness: RangeSignedness::default(),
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
            body: HirBlock::new(vec![HirStmt::new(HirStmtKind::ArrayFill(fill), span)], span),
            ..Default::default()
        };

        let ctx = Context::new();
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let m = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        m.verify().expect("valid IR");
        let ir = m.ir_text();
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
        use axle_hir::{
            FillByte, HirArrayFillStmt, HirFunction, HirParameter, HirProgram, HirRangeBinary,
            HirStmt, HirStmtKind, ParamId,
        };

        let span = Span::dummy();
        let mk_expr = |kind, ty| HirExpr::new(HirNodeId::new(0), span, ty, kind);

        // `fn f(arr : own<i8>, b : i8)` — the fill byte is the runtime
        // parameter `b`, replicated across a static `0..8` range.
        let arr_ty = HirType::HeapOwned(Box::new(HirType::I8));
        let param = |id, name: &str, ty| HirParameter {
            id,
            name: name.into(),
            ty,
            ownership: OwnershipKind::Borrowed,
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
                signedness: RangeSignedness::default(),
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
            body: HirBlock::new(vec![HirStmt::new(HirStmtKind::ArrayFill(fill), span)], span),
            ..Default::default()
        };

        let ctx = Context::new();
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let m = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        m.verify().expect("valid IR");
        let ir = m.ir_text();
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
        use axle_hir::{
            HirArrayMoveStmt, HirFunction, HirParameter, HirProgram, HirRangeBinary, HirStmt,
            HirStmtKind, ParamId,
        };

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
            ownership: OwnershipKind::Borrowed,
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
                signedness: RangeSignedness::default(),
            },
            dst_offset: 0,
            src_offset: 1,
        };
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            params: vec![param(ParamId::new(0), "arr", arr_ty)],
            body: HirBlock::new(vec![HirStmt::new(HirStmtKind::ArrayMove(mv), span)], span),
            ..Default::default()
        };

        let ctx = Context::new();
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let m = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        m.verify().expect("valid IR");
        let ir = m.ir_text();
        assert!(
            ir.contains("memmove"),
            "a same-array affine shift must emit an @llvm.memmove call; IR:\n{ir}"
        );
        assert!(
            !ir.contains("br i1"),
            "the memmove idiom must not leave a conditional-branch loop behind; IR:\n{ir}"
        );
    }

    /// A receiver that is not a buffer is refused by the shared resolver, and
    /// the report is **that** refusal — the one naming the type it was handed.
    ///
    /// The shape this pins is the one a second attempt destroys: the shared
    /// resolver lowers the receiver before it can refuse, so a lowerer that
    /// re-lowered it on the error edge would evaluate the receiver twice and
    /// then report its own vaguer message over the precise one.
    #[test]
    fn array_fill_refuses_a_non_buffer_receiver_by_naming_the_type() {
        use axle_hir::{
            FillByte, HirArrayFillStmt, HirFunction, HirProgram, HirRangeBinary, HirStmt,
            HirStmtKind,
        };

        use crate::error::{msg, CodegenError};

        let span = Span::dummy();
        let mk_expr = |kind, ty| HirExpr::new(HirNodeId::new(0), span, ty, kind);

        let fill = HirArrayFillStmt {
            // An `i32` is no buffer: it lowers to an integer, which is neither
            // a pointer nor an inline array.
            dst: mk_expr(HirExprKind::IntLiteral(7), HirType::I32),
            elem_ty: HirType::I32,
            range: HirRangeBinary {
                inclusive: false,
                lo: Box::new(mk_expr(HirExprKind::IntLiteral(0), HirType::I64)),
                hi: Box::new(mk_expr(HirExprKind::IntLiteral(4), HirType::I64)),
                signedness: RangeSignedness::default(),
            },
            value: mk_expr(HirExprKind::IntLiteral(0), HirType::I32),
            fill_byte: FillByte::Const(0),
        };
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body: HirBlock::new(vec![HirStmt::new(HirStmtKind::ArrayFill(fill), span)], span),
            ..Default::default()
        };

        let ctx = Context::new();
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let errors = compile_hir_to_module(&hir, &ctx, "t")
            .expect_err("an `i32` receiver has no buffer to fill");
        let expected = msg::index_receiver_not_indexable(&HirType::I32);
        assert!(
            errors.iter().any(|e| matches!(
                e,
                CodegenError::Internal { message } if *message == expected
            )),
            "the refusal must be the resolver's, which names the type — got {errors:?}"
        );
    }
}
