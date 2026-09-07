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
use axle_codegen_kernel::{expect_int, ElemGep};
use axle_hir::HirType;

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
    elem: &HirType,
    count: IntValue<'ctx>,
    v: BasicValueEnum<'ctx>,
    fill_byte: Option<IntValue<'ctx>>,
) -> Result<(), CodegenError> {
    if let Some(byte) = fill_byte {
        return emit_memset_fill(cg, buffer, elem, count, byte);
    }
    emit_loop_fill(cg, buffer, elem, count, v)
}

/// Lower the fast path — a single `llvm.memset` intrinsic call that
/// stamps `byte` across `count * sizeof(elem)` bytes starting at
/// `buffer`.
fn emit_memset_fill<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: PointerValue<'ctx>,
    elem: &HirType,
    count: IntValue<'ctx>,
    byte: IntValue<'ctx>,
) -> Result<(), CodegenError> {
    // Buffer is a typed array of `elem`'s storage type (heap from
    // `malloc_array_buffer` or stack alloca). Its alignment is at
    // least the element's natural alignment, which for primitive
    // scalars equals their byte size (i32 → 4, i64 → 8, f32 → 4,
    // f64 → 8, bool/char/i8 → 1). Pass that through to LLVM so the
    // memset lowering can widen to vector stores ; aggregates fall
    // back to align 1 — LLVM can still widen when it proves the
    // buffer's provenance, but it has nothing to start from.
    let align = super::layout::elem_align_bytes(cg, elem);

    // Constant-fold `count * sizeof(elem)` at emission time when
    // both operands are compile-time constants. inkwell's
    // `size_of()` returns a `ptrtoint sizeof` constexpr, so naive
    // emission produces
    //   `mul (i64 ptrtoint (ptr getelementptr (i8, null, i32 1) to i64),
    //        i64 N)`
    // which LLVM eventually folds — but pollutes the IR at every
    // opt level below -O1 and bloats compile time. Emit `i64 N`
    // directly when count is a literal and `elem` carries a storage
    // size (the byte width sema itself routed the allocation with).
    let static_elem_size = super::layout::elem_size_bytes(cg, elem);
    if let (Some(c), Some(s)) = (count.get_zero_extended_constant(), static_elem_size) {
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
            let total_v = cg
                .ir()
                .const_exact(cg.context.i64_type(), i128::from(total))?;
            cg.memset_buffer(buffer, align, byte, total_v)?;
        }
        return Ok(());
    }

    // No static byte width (composite element) or a runtime count: the
    // extent becomes a real `mul` against the LLVM storage type's
    // symbolic size, which is a genuine instruction here because one
    // operand is never a constant.
    let elem_size = cg
        .mcg
        .type_mapper
        .array_elem_storage_type(elem)?
        .size_of()
        .ok_or_else(|| internal_err(msg::FILL_HEAP_BUFFER_UNSIZED_ELEMENT))?;
    let i64_ty = elem_size.get_type();
    // `size_of()` returns an `i64` constant. Bring `count`
    // up to that width so `build_int_mul` doesn't trip on
    // mismatched widths. `build_int_z_extend_or_bit_cast` is the
    // no-op when the widths already match.
    let count_i64 =
        cg.ir()
            .int_z_extend_or_bit_cast(count, i64_ty, labels::LL_ARR_FILL_COUNT_I64)?;
    let total_bytes = cg
        .ir()
        .int_mul(count_i64, elem_size, labels::LL_ARR_FILL_BYTES)?;
    // `build_memset(dest, align, val, size)` lowers to
    // `@llvm.memset.p0.iN(ptr, i8 val, iN size, i1 isvolatile)`.
    cg.memset_buffer(buffer, align, byte, total_bytes)?;
    Ok(())
}

/// Fallback: open-coded fill loop for values that aren't a single
/// byte pattern (e.g. an `i32` literal whose top bytes differ from
/// its low byte).
fn emit_loop_fill<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: PointerValue<'ctx>,
    elem: &HirType,
    count: IntValue<'ctx>,
    v: BasicValueEnum<'ctx>,
) -> Result<(), CodegenError> {
    let elem_ty = cg.mcg.type_mapper.array_elem_storage_type(elem)?;
    let counter_ty = count.get_type();
    let zero = cg.ir().const_exact(counter_ty, 0)?;
    let one = cg.ir().const_exact(counter_ty, 1)?;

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
        cg.ir()
            .element_gep(ElemGep::Flat(elem_ty), buffer, cur, labels::LL_ARR_FILL_GEP)?
    };
    cg.ir().store(gep, v)?;
    let next = cg.ir().int_add(cur, one, labels::LL_ARR_FILL_NEXT)?;
    cg.ir().store(counter, next)?;
    cg.ir().br(cond_bb)?;

    cg.ir().position(exit_bb);
    Ok(())
}

#[cfg(test)]
mod size_inclusion_tests {
    use super::super::layout::align_for_size;
    use crate::hir_codegen::types::HirTypeMapper;
    use axle_hir::HirType;
    use inkwell::context::Context;
    use inkwell::types::BasicTypeEnum;
    use inkwell::AddressSpace;

    /// The byte extent every array path emits — the alloc request, the
    /// memset length, the folded GEP offset — is `HirType::storage_size_bytes`,
    /// the same function sema's `alloc_routing` sizes the allocation tier
    /// with. This pins the two halves that make that sound:
    ///
    /// 1. the derived alignment view (`align_for_size`) never diverges
    ///    from that byte size — every primitive sizes to a power of two;
    /// 2. the size describes the LLVM type the buffer is actually built
    ///    from, i.e. `array_elem_storage_type` maps each primitive to the
    ///    LLVM type of that width (`f32` → `float`, `f64` → `double`,
    ///    `Bool` → `i8` storage, `Char` → `i32`). A row that drifted would
    ///    size an `f32[N]` buffer as `double`s with no other symptom;
    ///    `l1d_float_array_element_width.axle` catches the same drift end
    ///    to end.
    #[test]
    fn test_element_layout_matches_sema_storage_size_bytes() {
        let ctx = Context::create();
        let mapper = HirTypeMapper::new(&ctx);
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
                Some(u64::from(align_for_size(sema))),
                sema,
                "align_for_size diverges from storage_size_bytes for {hir_ty:?}"
            );
            assert_eq!(
                mapper
                    .array_elem_storage_type(hir_ty)
                    .expect("a primitive element type always maps to an LLVM type"),
                *ll_ty,
                "array_elem_storage_type diverges from the sized LLVM type for {hir_ty:?}"
            );
            // Integer widths are machine-checkable, so cross-check them
            // rather than trusting the row: the sized LLVM type must hold
            // exactly the bits sema counted.
            if let BasicTypeEnum::IntType(t) = ll_ty {
                assert_eq!(
                    Some(u64::from(t.get_bit_width().div_ceil(8))),
                    sema,
                    "the LLVM integer width contradicts storage_size_bytes for {hir_ty:?}"
                );
            }
        }
    }
}
