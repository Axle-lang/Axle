//! Codegen for `HirStmtKind::ArrayFill` / `HirStmtKind::ArrayCopy` /
//! `HirStmtKind::ArrayMove`.
//!
//! Sema's `axle_sema_passes::hir_passes::array_idioms` synthesises these statements
//! when the body of a `for i of lo..hi` loop matches one of three shapes:
//!
//!   1. **Constant fill**: `arr[i] = byte_const`, lowered to
//!      `@llvm.memset(arr + lo, byte, (hi - lo) * sizeof(elem))`.
//!   2. **Element copy**: `dst[i] = src[i]` (distinct buffers), lowered to
//!      `@llvm.memcpy(dst + lo, src + lo, (hi - lo) * sizeof(elem))`.
//!   3. **Same-array affine shift**: `a[i + d] = a[i + s]` with `d < s`,
//!      lowered to `@llvm.memmove` since the two offsets address the same
//!      buffer at potentially overlapping ranges (LLVM has no `.inline`
//!      variant for `memmove`, so it always routes through the intrinsic).
//!
//! The match and soundness gates live in sema; codegen only emits the
//! intrinsic and never inspects loop bodies for idioms.

use axle_common::IntBits;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArrayBulkMode, BulkBounds};

use axle_hir::expr::{HirExpr, HirRangeBinary};
use axle_hir::stmt::{FillByte, HirArrayCopyStmt, HirArrayFillStmt, HirArrayMoveStmt};

use axle_codegen_llvm_kernel::compare::{IntCmp, OrderRel, Signedness};
use axle_codegen_llvm_kernel::ir::{Int, Pointer, SsaIdentity};

use super::bulk_bounds::{self, BulkRange, BulkSide};
use crate::aggregates::array;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::optimization::intrinsics::memcpy_inline::emit_memcpy_inline;
use crate::{mem, ProgramCodegen};

/// The element a bulk operation moves: its type and its size in bytes as an
/// `i64` operand.
#[derive(Clone, Copy)]
struct BulkElement<'a, 'ctx> {
    ty: &'a HirType,
    size: Int<'ctx>,
}

/// Lowers `HirStmtKind::ArrayFill` to a memset of the byte sema stamped on
/// `fill.fill_byte`.
///
/// [`FillByte::Const`] passes a constant `i8` straight to the memset.
/// [`FillByte::Runtime`], reserved for a single-byte element, lowers the carried
/// expression once and normalises it to the `i8` operand (a `bool`/`i1`
/// zero-extends; an `i8` is used as-is).
pub(crate) fn lower_array_fill<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fill: &HirArrayFillStmt,
) -> Result<(), CodegenError> {
    let byte = match &fill.fill_byte {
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
    emit_memset_for_range(cg, fill, byte)
}

/// Lowers `HirStmtKind::ArrayCopy` to a memcpy. Sema guarantees both receivers
/// are indexable buffers of the same element type.
///
/// The same-SSA-pointer test in [`emit_memcpy_for_range`] stays because sema
/// can only filter on textual identity, not LLVM SSA identity; it runs
/// **after** the bounds trap, so a copy onto its own buffer still stops the
/// program on an out-of-range span even though it moves no bytes.
///
/// A [`BulkBounds::Checked`] copy traps before copying when its range passes
/// either buffer ([`bulk_bounds::trap_outside`]).
pub(crate) fn lower_array_copy<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    copy: &HirArrayCopyStmt,
) -> Result<(), CodegenError> {
    if copy.dst.ty.peel_indexable().is_none() || copy.src.ty.peel_indexable().is_none() {
        return Err(internal_err(msg::ARRAY_COPY_NON_INDEXABLE_RECEIVER));
    }
    emit_memcpy_for_range(cg, copy)
}

/// Lowers `HirStmtKind::ArrayMove` to a memmove. Sema recognises this shape
/// only for a same-array affine index shift (`a[i + dst_offset] = a[i +
/// src_offset]`, `dst_offset < src_offset`), the direction in which the loop's
/// sequential semantics equals `@llvm.memmove`.
///
/// `dst` and `src` denote the identical buffer, so the pointer is resolved from
/// each receiver independently and offset twice; both read the same underlying
/// local and yield the same runtime address even when their SSA values differ.
pub(crate) fn lower_array_move<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shift: &HirArrayMoveStmt,
) -> Result<(), CodegenError> {
    if !shift.dst.ty.is_pointer_like() || !shift.src.ty.is_pointer_like() {
        return Err(internal_err(msg::ARRAY_MOVE_NON_POINTER_RECEIVER));
    }
    let element = bulk_element(cg, &shift.elem_ty, msg::MEMMOVE_IDIOM_UNSIZED)?;
    // Both sides carry the same element type, so one alignment proof covers both.
    let align = array::elem_alignment(cg, &shift.elem_ty)?.bytes();

    let dst_buffer = resolve_array_buffer_ptr(cg, &shift.dst)?;
    let src_buffer = resolve_array_buffer_ptr(cg, &shift.src)?;

    // Lowered once and shared by both offsets: a second evaluation would repeat
    // the original loop header's side effects.
    let range = lower_range_bounds(cg, &shift.range)?;
    let total_bytes = cg
        .ir()
        .int_mul(range.count, element.size, labels::LL_ARR_FILL_BYTES)?;
    let dst_start = shifted_start_bytes(cg, range.lo, shift.dst_offset, element)?;
    let src_start = shifted_start_bytes(cg, range.lo, shift.src_offset, element)?;

    let dst_ptr = offset_buffer(cg, dst_buffer, dst_start)?;
    let src_ptr = offset_buffer(cg, src_buffer, src_start)?;
    cg.memmove_buffer(dst_ptr, align, src_ptr, align, total_bytes)?;
    Ok(())
}

/// `elem`'s storage size as an `i64` operand, refusing with `unsized_message`
/// when the element has none.
fn bulk_element<'a, 'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    elem: &'a HirType,
    unsized_message: &str,
) -> Result<BulkElement<'a, 'ctx>, CodegenError> {
    let storage_ty = cg.mcg.type_mapper.array_elem_storage_type(elem)?;
    let size = cg
        .ir()
        .type_size_i64(storage_ty, labels::LL_ELEM_SIZE)
        .map_err(|_| internal_err(unsized_message))?;
    Ok(BulkElement { ty: elem, size })
}

/// Lowers `range.lo` / `range.hi` to the `i64` induction start and the
/// non-negative-clamped element count: the one door every bulk lowerer here
/// takes, `ArrayMove` for both sides and [`scale_extent`] for the single-side
/// `memset` / `memcpy`.
///
/// Each bound is lowered **exactly once**: the original `for i of lo..hi` header
/// evaluated it once, and a second evaluation repeats its side effects and can
/// answer a different number, here the length of an `@llvm.memset` /
/// `@llvm.memcpy` over a buffer sized from the first answer.
///
/// The count is clamped to `max(count, 0)`. A reversed dynamic range (`hi < lo`)
/// runs the original loop **zero** times; as a length it would be a negative
/// `i64`, which LLVM reads as a multi-exabyte unsigned span. Sema's
/// `array_idioms` does not gate the runtime-bounds case, so the clamp preserves
/// the zero-iteration reading.
fn lower_range_bounds<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    range: &HirRangeBinary,
) -> Result<BulkRange<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let lo_v = cg.lower_int(&range.lo)?;
    let hi_v = cg.lower_int(&range.hi)?;
    // Each bound widens by its own type: an unsigned bound with its high bit set
    // is a large count, not a negative one.
    let lo_i64 = cg.ir().int_widen(
        lo_v,
        i64_ty,
        Signedness::from_signed(range.lo.ty.scalar_signedness().is_signed()),
        labels::LL_ARR_FILL_COUNT_I64,
    )?;
    let hi_i64 = cg.ir().int_widen(
        hi_v,
        i64_ty,
        Signedness::from_signed(range.hi.ty.scalar_signedness().is_signed()),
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
    Ok(BulkRange { lo: lo_i64, count })
}

/// `(lo + index_offset) * elem_size`, constant-folded when both the shifted
/// start and the element size are statically known. The start-offset half of
/// [`scale_extent`], extended with the compile-time `index_offset` of an
/// `ArrayMove`.
fn shifted_start_bytes<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    lo_i64: Int<'ctx>,
    index_offset: i64,
    element: BulkElement<'_, 'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let offset_const = cg.ir().const_exact(i64_ty, i128::from(index_offset))?;
    let shifted_lo = cg
        .ir()
        .int_add(lo_i64, offset_const, labels::LL_ARR_FILL_COUNT_I64)?;
    // Fold only a non-negative shifted start: a negative one would const-fold a
    // huge unsigned offset, so it takes the dynamic multiply.
    let folded = array::elem_size_bytes(cg, element.ty)
        .zip(shifted_lo.sign_extended())
        .filter(|(_, lo_const)| *lo_const >= 0);
    if let Some((size, lo_const)) = folded {
        return const_bytes(cg, lo_const, size);
    }
    Ok(cg
        .ir()
        .int_mul(shifted_lo, element.size, labels::LL_ARR_FILL_BYTES)?)
}

/// `elements * element_size` as an `i64` constant, saturating. Callers pass only
/// non-negative `elements`: read as `u64`, a negative one would be a huge span.
fn const_bytes<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    elements: i64,
    element_size: u64,
) -> Result<Int<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let bytes = (elements as u64).saturating_mul(element_size);
    Ok(cg.ir().const_exact(i64_ty, i128::from(bytes))?)
}

/// Emits the memset over the clamped range, from the element's alignment.
fn emit_memset_for_range<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fill: &HirArrayFillStmt,
    byte: Int<'ctx>,
) -> Result<(), CodegenError> {
    let element = bulk_element(cg, &fill.elem_ty, msg::MEMSET_IDIOM_UNSIZED)?;
    let buffer = resolve_array_buffer_ptr(cg, &fill.dst)?;
    // Stating the alignment lets LLVM widen the memset to vector stores.
    let align = array::elem_alignment(cg, &fill.elem_ty)?.bytes();

    let range = lower_range_bounds(cg, &fill.range)?;
    let (start_offset_bytes, total_bytes) = scale_extent(cg, range, element)?;
    let dst = offset_buffer(cg, buffer, start_offset_bytes)?;
    cg.memset_buffer(dst, align, byte, total_bytes)?;
    Ok(())
}

/// Emits the bounds trap of a checked copy, then the memcpy sema's lowering mode
/// picks.
fn emit_memcpy_for_range<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    copy: &HirArrayCopyStmt,
) -> Result<(), CodegenError> {
    let element = bulk_element(cg, &copy.elem_ty, msg::MEMCPY_IDIOM_UNSIZED)?;

    // Both buffers carry the same element type, so one alignment proof covers
    // `dst` and `src`.
    let align = array::elem_alignment(cg, &copy.elem_ty)?;
    let dst_buffer = resolve_array_buffer_ptr(cg, &copy.dst)?;
    let src_buffer = resolve_array_buffer_ptr(cg, &copy.src)?;
    let range = lower_range_bounds(cg, &copy.range)?;
    if let BulkBounds::Checked { dst_len, src_len } = copy.bounds {
        let dst = BulkSide {
            receiver: &copy.dst,
            len: dst_len,
        };
        let src = BulkSide {
            receiver: &copy.src,
            len: src_len,
        };
        bulk_bounds::trap_outside(cg, range, dst, src)?;
    }

    // `arr[i] = arr[i]` copies nothing, and `llvm.memcpy` over an overlapping
    // range is UB; the bounds trap above still fires for an out-of-range span.
    if dst_buffer.ssa_id() == src_buffer.ssa_id() {
        return Ok(());
    }
    let (start_offset_bytes, total_bytes) = scale_extent(cg, range, element)?;
    let dst_ptr = offset_buffer(cg, dst_buffer, start_offset_bytes)?;
    let src_ptr = offset_buffer(cg, src_buffer, start_offset_bytes)?;

    // `Inline` is a fixed load+store sequence (`@llvm.memcpy.inline`);
    // `RuntimeIntrinsic` leaves the form to `@llvm.memcpy`'s own heuristics.
    match copy.lower_mode {
        ArrayBulkMode::Inline { bytes } => {
            emit_memcpy_inline(cg, dst_ptr, src_ptr, bytes as u64, align)?;
        }
        ArrayBulkMode::RuntimeIntrinsic => {
            cg.memcpy_buffer(dst_ptr, align.bytes(), src_ptr, align.bytes(), total_bytes)?;
        }
    }
    Ok(())
}

/// Advances a byte-addressed buffer by `start_offset_bytes`; a zero constant
/// offset (`lo == 0`) returns the buffer unchanged, with no redundant GEP.
fn offset_buffer<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    buffer: Pointer<'ctx>,
    start_offset_bytes: Int<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    if start_offset_bytes.is_const() && start_offset_bytes.zero_extended() == Some(0) {
        return Ok(buffer);
    }
    // SAFETY: the offset stays within the allocation. `array_idioms` emits a bulk
    // op only when it proved the `[lo, hi)` span lies within the buffer's element
    // count, or, for a `BulkBounds::Checked` copy, after `bulk_bounds::trap_outside`
    // stopped a span past either buffer; an unproven span keeps the guarded scalar
    // loop, and a reversed range is clamped to zero length.
    let gep = unsafe {
        cg.ir()
            .byte_gep(buffer, start_offset_bytes, labels::LL_INDEX_GEP)?
    };
    Ok(gep)
}

/// The element-0 pointer of a bulk operation's array receiver.
///
/// One call, its refusal propagated rather than retried: the shared resolver
/// lowers the receiver before it can refuse, so a second attempt would evaluate
/// an expression the original loop evaluated once, and would only replace a
/// refusal that names the type with one that does not.
fn resolve_array_buffer_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
) -> Result<Pointer<'ctx>, CodegenError> {
    mem::receiver_base_ptr(cg, receiver, labels::LL_ARR_TMP)
}

/// The `(start offset, total length)` byte pair a single-side `memset` /
/// `memcpy` takes: [`lower_range_bounds`]'s element pair scaled by the element
/// width, const-folded when the start, the count and the element's static width
/// are known, else real multiplies.
///
/// The bounds come through the one door, so this side and `ArrayMove`'s cannot
/// evaluate a bound a different number of times, and a checked copy tests the
/// values it copies.
fn scale_extent<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    range: BulkRange<'ctx>,
    element: BulkElement<'_, 'ctx>,
) -> Result<(Int<'ctx>, Int<'ctx>), CodegenError> {
    // Fold only a non-negative offset and strictly-positive count: a reversed
    // literal range yields a negative count that as `u64` would const-fold a
    // multi-exabyte memset, so it takes the dynamic path.
    let folded = array::elem_size_bytes(cg, element.ty)
        .zip(range.lo.sign_extended().zip(range.count.sign_extended()))
        .filter(|(_, (lo_const, count_const))| *lo_const >= 0 && *count_const > 0);
    if let Some((size, (lo_const, count_const))) = folded {
        let start = const_bytes(cg, lo_const, size)?;
        let total = const_bytes(cg, count_const, size)?;
        return Ok((start, total));
    }
    let start_offset_bytes = cg
        .ir()
        .int_mul(range.lo, element.size, labels::LL_ARR_FILL_BYTES)?;
    let total_bytes = cg
        .ir()
        .int_mul(range.count, element.size, labels::LL_ARR_FILL_BYTES)?;
    Ok((start_offset_bytes, total_bytes))
}

/// Clamps a signed `i64` element count to `max(count, 0)` with `select (count
/// s>= 0), count, 0`, so a reversed dynamic range yields a zero-length bulk op
/// rather than a huge unsigned span.
///
/// A constant count stays constant: the compare and select fold at assembly
/// time, so `sign_extended` on the clamped count still answers a number.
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

#[cfg(test)]
mod tests {
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{ArrayBulkMode, BulkBounds, RangeSignedness};

    use axle_hir::expr::{HirExpr, HirExprKind, HirRangeBinary};
    use axle_hir::program::{HirFunction, HirParameter, HirProgram};
    use axle_hir::query::array_fill;
    use axle_hir::stmt::{
        FillByte, HirArrayCopyStmt, HirArrayFillStmt, HirArrayMoveStmt, HirBlock, HirStmt,
        HirStmtKind,
    };

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::compile_hir_to_module;
    use crate::error::{msg, CodegenError};

    /// The byte written by the fill fixtures; any value that is not a
    /// replicated pattern would also do.
    const FILL_BYTE: u8 = 0;
    /// Element count of the constant-range fixtures.
    const RANGE_ELEMENTS: i128 = 8;
    /// Width of the `i32` elements the fixtures copy.
    const I32_BYTES: i128 = 4;

    fn lit(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    /// An `i64` bound literal, the type the range fixtures are written in.
    fn bound(value: i128) -> HirExpr {
        lit(HirExprKind::IntLiteral(value), HirType::I64)
    }

    fn range(lo: i128, hi: i128, inclusive: bool) -> HirRangeBinary {
        HirRangeBinary {
            inclusive,
            lo: Box::new(bound(lo)),
            hi: Box::new(bound(hi)),
            signedness: RangeSignedness::default(),
        }
    }

    /// A borrowed `own<elem>` parameter `id`, with the expression that reads it.
    fn buffer(id: u32, name: &str, elem: HirType) -> (HirParameter, HirExpr) {
        let ty = HirType::HeapOwned(Box::new(elem));
        let param = HirParameter {
            id: ParamId::new(id),
            name: name.into(),
            ty: ty.clone(),
            ownership: OwnershipKind::Borrowed,
            span: Span::dummy(),
            ..Default::default()
        };
        (param, lit(HirExprKind::Param(ParamId::new(id)), ty))
    }

    /// `fn f(params) { <kind> }` as a program.
    fn one_statement_program(params: Vec<HirParameter>, kind: HirStmtKind) -> HirProgram {
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            params,
            body: HirBlock::new(vec![HirStmt::new(kind, Span::dummy())], Span::dummy()),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        hir
    }

    fn lower_to_ir(hir: &HirProgram) -> String {
        let ctx = Context::new();
        let module = compile_hir_to_module(hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
        module.ir_text()
    }

    fn lowering_errors(hir: &HirProgram) -> Vec<CodegenError> {
        let ctx = Context::new();
        compile_hir_to_module(hir, &ctx, "t").expect_err("the program must be refused")
    }

    /// The call instructions of `ir` that name `callee`.
    fn calls_to<'a>(ir: &'a str, callee: &str) -> Vec<&'a str> {
        ir.lines()
            .filter(|line| line.contains(" call ") && line.contains(callee))
            .collect()
    }

    fn fill_of(dst: HirExpr, range: HirRangeBinary) -> HirArrayFillStmt {
        HirArrayFillStmt {
            dst,
            elem_ty: HirType::I32,
            range,
            value: lit(HirExprKind::IntLiteral(i128::from(FILL_BYTE)), HirType::I32),
            fill_byte: FillByte::Const(FILL_BYTE),
        }
    }

    fn copy_of(
        dst: HirExpr,
        src: HirExpr,
        range: HirRangeBinary,
        lower_mode: ArrayBulkMode,
    ) -> HirArrayCopyStmt {
        HirArrayCopyStmt {
            dst,
            src,
            elem_ty: HirType::I32,
            range,
            lower_mode,
            bounds: BulkBounds::Proven,
        }
    }

    fn move_of(
        dst: HirExpr,
        src: HirExpr,
        range: HirRangeBinary,
        dst_offset: i64,
        src_offset: i64,
    ) -> HirArrayMoveStmt {
        HirArrayMoveStmt {
            dst,
            src,
            elem_ty: HirType::I32,
            range,
            dst_offset,
            src_offset,
        }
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

    /// A constant `0..8` fill of `i32` sizes its memset by the element width:
    /// eight elements of four bytes.
    #[test]
    fn test_array_fill_constant_range_sizes_the_memset_by_the_element_width() {
        let (arr, arr_expr) = buffer(0, "arr", HirType::I32);
        let fill = fill_of(arr_expr, range(0, RANGE_ELEMENTS, false));
        let ir = lower_to_ir(&one_statement_program(
            vec![arr],
            HirStmtKind::ArrayFill(fill),
        ));
        let memsets = calls_to(&ir, "llvm.memset");
        assert_eq!(memsets.len(), 1, "IR was:\n{ir}");
        let total = RANGE_ELEMENTS * I32_BYTES;
        assert!(
            memsets[0].contains(&format!("i64 {total},")),
            "the memset must cover the whole range in bytes — IR was:\n{ir}",
        );
    }

    /// An inclusive `0..=3` fill covers four elements, the upper bound included.
    #[test]
    fn test_array_fill_inclusive_range_counts_the_upper_bound() {
        const LAST_INDEX: i128 = 3;
        let (arr, arr_expr) = buffer(0, "arr", HirType::I32);
        let fill = fill_of(arr_expr, range(0, LAST_INDEX, true));
        let ir = lower_to_ir(&one_statement_program(
            vec![arr],
            HirStmtKind::ArrayFill(fill),
        ));
        let memsets = calls_to(&ir, "llvm.memset");
        assert_eq!(memsets.len(), 1, "IR was:\n{ir}");
        let total = (LAST_INDEX + 1) * I32_BYTES;
        assert!(
            memsets[0].contains(&format!("i64 {total},")),
            "the inclusive bound adds one element — IR was:\n{ir}",
        );
    }

    /// A literal reversed range `8..0` runs the original loop zero times, so its
    /// memset is zero bytes long, never a negative length read as a huge span.
    #[test]
    fn test_array_fill_reversed_literal_range_clamps_the_memset_to_zero_bytes() {
        let (arr, arr_expr) = buffer(0, "arr", HirType::I32);
        let fill = fill_of(arr_expr, range(RANGE_ELEMENTS, 0, false));
        let ir = lower_to_ir(&one_statement_program(
            vec![arr],
            HirStmtKind::ArrayFill(fill),
        ));
        let memsets = calls_to(&ir, "llvm.memset");
        assert_eq!(memsets.len(), 1, "IR was:\n{ir}");
        assert!(
            !memsets[0].contains("i64 -"),
            "a reversed range must not yield a negative length — IR was:\n{ir}",
        );
        assert!(
            memsets[0].contains("i64 0,"),
            "a reversed range must clamp to a zero length — IR was:\n{ir}",
        );
    }

    /// Two distinct buffers copied over a constant range become exactly one
    /// `llvm.memcpy` call.
    #[test]
    fn test_array_copy_between_distinct_buffers_emits_one_memcpy() {
        let (dst, dst_expr) = buffer(0, "dst", HirType::I32);
        let (src, src_expr) = buffer(1, "src", HirType::I32);
        let copy = copy_of(
            dst_expr,
            src_expr,
            range(0, RANGE_ELEMENTS, false),
            ArrayBulkMode::RuntimeIntrinsic,
        );
        let ir = lower_to_ir(&one_statement_program(
            vec![dst, src],
            HirStmtKind::ArrayCopy(copy),
        ));
        assert_eq!(calls_to(&ir, "llvm.memcpy.p0").len(), 1, "IR was:\n{ir}");
    }

    /// `arr[i] = arr[i]` moves no bytes: the copy onto its own buffer emits no
    /// memcpy, since an overlapping `llvm.memcpy` would be undefined.
    #[test]
    fn test_array_copy_onto_its_own_buffer_emits_no_memcpy() {
        let (arr, arr_expr) = buffer(0, "arr", HirType::I32);
        let copy = copy_of(
            arr_expr.clone(),
            arr_expr,
            range(0, RANGE_ELEMENTS, false),
            ArrayBulkMode::RuntimeIntrinsic,
        );
        let ir = lower_to_ir(&one_statement_program(
            vec![arr],
            HirStmtKind::ArrayCopy(copy),
        ));
        assert!(calls_to(&ir, "llvm.memcpy").is_empty(), "IR was:\n{ir}");
    }

    /// A copy sema marked `Inline` takes the fixed load-store sequence, so no
    /// runtime `llvm.memcpy` call is left in the body.
    #[test]
    fn test_array_copy_inline_mode_avoids_the_runtime_memcpy_intrinsic() {
        const INLINE_BYTES: u32 = 8;
        let (dst, dst_expr) = buffer(0, "dst", HirType::I32);
        let (src, src_expr) = buffer(1, "src", HirType::I32);
        let copy = copy_of(
            dst_expr,
            src_expr,
            range(0, 2, false),
            ArrayBulkMode::Inline {
                bytes: INLINE_BYTES,
            },
        );
        let ir = lower_to_ir(&one_statement_program(
            vec![dst, src],
            HirStmtKind::ArrayCopy(copy),
        ));
        assert!(calls_to(&ir, "llvm.memcpy.p0").is_empty(), "IR was:\n{ir}");
    }

    /// A copy whose receiver is an `i32` has no buffer to copy from, and is
    /// refused with the idiom's own message.
    #[test]
    fn test_array_copy_non_indexable_receiver_is_refused() {
        let (src, src_expr) = buffer(0, "src", HirType::I32);
        let scalar_dst = lit(HirExprKind::IntLiteral(7), HirType::I32);
        let copy = copy_of(
            scalar_dst,
            src_expr,
            range(0, RANGE_ELEMENTS, false),
            ArrayBulkMode::RuntimeIntrinsic,
        );
        let errors = lowering_errors(&one_statement_program(
            vec![src],
            HirStmtKind::ArrayCopy(copy),
        ));
        let expected = msg::ARRAY_COPY_NON_INDEXABLE_RECEIVER;
        assert!(
            errors.iter().any(|e| matches!(
                e,
                CodegenError::Internal { message } if *message == expected
            )),
            "got {errors:?}",
        );
    }

    /// A move whose receivers are scalars is refused, since a shift needs a
    /// buffer to offset.
    #[test]
    fn test_array_move_non_pointer_receiver_is_refused() {
        let scalar = || lit(HirExprKind::IntLiteral(7), HirType::I32);
        let mv = move_of(scalar(), scalar(), range(0, RANGE_ELEMENTS, false), 0, 1);
        let errors = lowering_errors(&one_statement_program(vec![], HirStmtKind::ArrayMove(mv)));
        let expected = msg::ARRAY_MOVE_NON_POINTER_RECEIVER;
        assert!(
            errors.iter().any(|e| matches!(
                e,
                CodegenError::Internal { message } if *message == expected
            )),
            "got {errors:?}",
        );
    }

    /// The memmove of `a[i] = a[i + 1]` over `0..7` moves seven `i32` elements:
    /// its length is the range's count times the element width.
    #[test]
    fn test_array_move_shift_sizes_the_memmove_by_the_range_in_bytes() {
        const SHIFTED_ELEMENTS: i128 = 7;
        let (arr, arr_expr) = buffer(0, "arr", HirType::I32);
        let mv = move_of(
            arr_expr.clone(),
            arr_expr,
            range(0, SHIFTED_ELEMENTS, false),
            0,
            1,
        );
        let ir = lower_to_ir(&one_statement_program(
            vec![arr],
            HirStmtKind::ArrayMove(mv),
        ));
        let moves = calls_to(&ir, "llvm.memmove");
        assert_eq!(moves.len(), 1, "IR was:\n{ir}");
        assert!(
            ir.contains(&format!("mul i64 {SHIFTED_ELEMENTS}, ")),
            "the memmove must span the range in bytes — IR was:\n{ir}",
        );
    }
}
