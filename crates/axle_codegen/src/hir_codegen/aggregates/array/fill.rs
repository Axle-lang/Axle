//! Heap-buffer fill paths.
//!
//! Two paths share the same caller surface:
//!
//! * `emit_memset_fill` — single `llvm.memset.p0.i*` intrinsic call
//!   when `value` is a byte-replicable constant (zeros, all-ones,
//!   byte-repeated patterns).
//! * `emit_loop_fill` — open-coded element loop fallback when the
//!   fill value's bytes differ.
//!
//! Which path runs is the sema-stamped `fill_byte` on the `ArrayRepeat`
//! node (`Some(b)` ⇒ memset, `None` ⇒ loop): codegen reads the byte
//! rather than re-classifying the lowered value (CONV-001).

use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};
use inkwell::IntPredicate;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::expect_int;

/// Walk a freshly-malloc'd `count`-element heap buffer and store
/// `value` into every slot. The fast path emits a single
/// `llvm.memset.p0.i*` intrinsic when `value` is a byte-replicable
/// constant — covers `i32[N] = i32[N]` (zeros), `bool[N] = bool[N]`
/// (false bytes), `bool[N](true)` (0x01 bytes), pointer arrays
/// initialised to `null`, etc. LLVM's backend lowers `memset` to
/// `rep stosb` / SIMD stores, which is orders of magnitude faster
/// than an open-coded element loop at -O0 and what the
/// `loop-idiom-recognize` pass would do at -O3 anyway.
///
/// The fallback path (non-replicable fill values, e.g.
/// `i32[N](read_random())`) keeps the original loop emission. The
/// loop counter takes its width from `count` so a 64-bit count
/// drives a 64-bit induction variable.
/// Fill `buffer` with the already-lowered (and storage-widened)
/// `value`. The caller has computed the byte-replicable byte (if
/// any) so we don't classify twice.
pub(super) fn fill_heap_buffer_with<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: PointerValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count: IntValue<'ctx>,
    v: BasicValueEnum<'ctx>,
    fill_byte: Option<IntValue<'ctx>>,
) -> Result<(), CodegenError> {
    if let Some(byte) = fill_byte {
        return emit_memset_fill(cg, buffer, elem_ty, count, byte);
    }
    emit_loop_fill(cg, buffer, elem_ty, count, v)
}

/// Lower the fast path — a single `llvm.memset` intrinsic call that
/// stamps `byte` across `count * sizeof(elem_ty)` bytes starting at
/// `buffer`.
fn emit_memset_fill<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: PointerValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count: IntValue<'ctx>,
    byte: IntValue<'ctx>,
) -> Result<(), CodegenError> {
    let elem_size = elem_ty
        .size_of()
        .ok_or_else(|| internal_err(msg::FILL_HEAP_BUFFER_UNSIZED_ELEMENT))?;
    let i64_ty = elem_size.get_type();

    // Constant-fold `count * sizeof(elem)` at emission time when
    // both operands are compile-time constants. inkwell's
    // `size_of()` returns a `ptrtoint sizeof` constexpr, so naive
    // emission produces
    //   `mul (i64 ptrtoint (ptr getelementptr (i8, null, i32 1) to i64),
    //        i64 N)`
    // which LLVM eventually folds — but pollutes the IR at every
    // opt level below -O1 and bloats compile time. Emit `i64 N`
    // directly when count is a literal and the elem is a known-
    // scalar type whose byte width we can resolve at codegen time.
    // Buffer is a typed array `[N x elem_ty]` (heap from
    // `build_array_malloc` or stack alloca). Its alignment is at
    // least the element's natural alignment, which for primitive
    // scalars equals their byte size (i32 → 4, i64 → 8, f32 → 4,
    // f64 → 8, bool/char/i8 → 1). Pass that through to LLVM so the
    // memset lowering can widen to vector stores ; aggregates fall
    // back to align 1 — LLVM can still widen when it proves the
    // buffer's provenance, but it has nothing to start from.
    let align = super::alloc::scalar_align_bytes(elem_ty);

    if let (Some(c), Some(s)) = (
        count.get_zero_extended_constant(),
        super::alloc::static_size_bytes(elem_ty),
    ) {
        let total = c.saturating_mul(s);
        // A small constant-size fill is forced inline as a fixed store
        // sequence (`@llvm.memset.inline`) so it never becomes a libc
        // `memset` call; larger sizes keep LLVM's inline-vs-call choice.
        // The inline-vs-regular pick is emission policy, not semantics —
        // both fill the same bytes.
        if total <= axle_common::limits::MEMCPY_INLINE_MAX_BYTES {
            crate::hir_codegen::optimization::intrinsics::memset_inline::emit_memset_inline(
                cg, buffer, byte, total, align,
            )?;
        } else {
            let total_v = i64_ty.const_int(total, false);
            cg.ir().memset(buffer, align, byte, total_v)?;
        }
        return Ok(());
    }

    // `elem_ty.size_of()` returns an `i64` constant. Bring `count`
    // up to that width so `build_int_mul` doesn't trip on
    // mismatched widths. `build_int_z_extend_or_bit_cast` is the
    // no-op when the widths already match.
    let count_i64 =
        cg.ir()
            .int_z_extend_or_bit_cast(count, i64_ty, labels::LL_ARR_FILL_COUNT_I64)?;
    let total_bytes =
        cg.mcg
            .builder
            .build_int_mul(count_i64, elem_size, labels::LL_ARR_FILL_BYTES)?;
    // `build_memset(dest, align, val, size)` lowers to
    // `@llvm.memset.p0.iN(ptr, i8 val, iN size, i1 isvolatile)`.
    cg.ir().memset(buffer, align, byte, total_bytes)?;
    Ok(())
}

/// Fallback: open-coded fill loop for values that aren't a single
/// byte pattern (e.g. an `i32` literal whose top bytes differ from
/// its low byte).
fn emit_loop_fill<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: PointerValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
    count: IntValue<'ctx>,
    v: BasicValueEnum<'ctx>,
) -> Result<(), CodegenError> {
    let counter_ty = count.get_type();
    let zero = counter_ty.const_int(0, false);
    let one = counter_ty.const_int(1, false);

    let function = cg
        .ir()
        .insert_block()
        .ok_or_else(|| internal_err(msg::FILL_HEAP_BUFFER_NO_INSERT_BLOCK))?
        .get_parent()
        .ok_or_else(|| internal_err(msg::FILL_HEAP_BUFFER_DETACHED_BLOCK))?;
    let cond_bb = cg.ir().append_in(function, labels::LL_ARR_FILL_COND);
    let body_bb = cg.ir().append_in(function, labels::LL_ARR_FILL_BODY);
    let exit_bb = cg.ir().append_in(function, labels::LL_ARR_FILL_EXIT);

    let counter = cg.build_entry_alloca(counter_ty.into(), labels::LL_ARR_FILL_I)?;
    cg.ir().store(counter, zero)?;
    cg.ir().br(cond_bb)?;

    cg.ir().position(cond_bb);
    let cur = expect_int(
        cg.ir().load(counter_ty, counter, labels::LL_ARR_FILL_CUR)?,
        "array-fill loop counter loads as an integer",
    )?;
    let cmp = cg
        .ir()
        .int_compare(IntPredicate::ULT, cur, count, labels::LL_ARR_FILL_CMP)?;
    cg.ir().cond_br(cmp, body_bb, exit_bb)?;

    cg.ir().position(body_bb);
    // SAFETY: `cur` is the loop counter, kept in `0..count` by the
    // `ULT cur, count` guard above, and `buffer` is the `count`-element
    // allocation being filled — so the in-bounds GEP never steps past
    // the backing storage.
    let gep = unsafe {
        cg.mcg
            .builder
            .build_in_bounds_gep(elem_ty, buffer, &[cur], labels::LL_ARR_FILL_GEP)?
    };
    cg.ir().store(gep, v)?;
    let next = cg
        .mcg
        .builder
        .build_int_add(cur, one, labels::LL_ARR_FILL_NEXT)?;
    cg.ir().store(counter, next)?;
    cg.ir().br(cond_bb)?;

    cg.ir().position(exit_bb);
    Ok(())
}

#[cfg(test)]
mod size_inclusion_tests {
    use super::super::alloc::{scalar_align_bytes, static_size_bytes};
    use axle_hir::HirType;
    use inkwell::context::Context;
    use inkwell::types::BasicTypeEnum;
    use inkwell::AddressSpace;

    /// Sema ⊆ codegen: every primitive byte size sema computes via
    /// `HirType::storage_size_bytes` must be reproduced *identically* by
    /// the single codegen size table `static_size_bytes` (fill, alloc
    /// and `loops::idiom` all read it, so a fill/alloc byte extent can no
    /// longer disagree with the size sema used to route the tier). The
    /// derived `scalar_align_bytes` view must equal that byte size for
    /// every primitive (all size to a power of two).
    #[test]
    fn test_codegen_size_table_matches_sema_storage_size_bytes() {
        let ctx = Context::create();
        let ptr = ctx.ptr_type(AddressSpace::default());
        // Each row pairs a primitive `HirType` sema can size with the
        // LLVM `BasicTypeEnum` codegen lowers it to.
        let cases: [(HirType, BasicTypeEnum); 9] = [
            (HirType::I8, ctx.i8_type().into()),
            (HirType::Bool, ctx.i8_type().into()),
            (HirType::I16, ctx.i16_type().into()),
            (HirType::I32, ctx.i32_type().into()),
            (HirType::Char, ctx.i32_type().into()),
            (HirType::F32, ctx.f32_type().into()),
            (HirType::I64, ctx.i64_type().into()),
            (HirType::F64, ctx.f64_type().into()),
            (HirType::Ptr(None), ptr.into()),
        ];
        for (hir_ty, ll_ty) in &cases {
            let sema = hir_ty.storage_size_bytes();
            assert!(sema.is_some(), "test setup: sema must size {hir_ty:?}");
            assert_eq!(
                static_size_bytes(*ll_ty),
                sema,
                "static_size_bytes diverges from sema storage_size_bytes for {hir_ty:?}"
            );
            // The alignment view is the same value for every primitive
            // (each sizes to a power of two).
            assert_eq!(
                Some(u64::from(scalar_align_bytes(*ll_ty))),
                sema,
                "scalar_align_bytes diverges from the size table for {hir_ty:?}"
            );
        }
    }
}
