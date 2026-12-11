//! Heap-buffer fill paths.
//!
//! * `emit_memset_fill`: one `llvm.memset` when the value is a byte-replicable
//!   constant (zeros, all-ones, byte-repeated patterns).
//! * `emit_loop_fill`: an element loop when the fill value's bytes differ.
//!
//! The sema-stamped `fill_byte` on the `ArrayRepeat` node picks the path
//! (`Some(b)` memset, `None` loop); codegen never re-classifies the lowered
//! value.

use axle_common::{limits, IntBits};
use axle_hir::HirType;

use axle_codegen_llvm_kernel::bounds::{InBounds, IndexProof};
use axle_codegen_llvm_kernel::compare::Signedness;
use axle_codegen_llvm_kernel::ir::{ElemGep, Int, Pointer, Value};
use axle_codegen_llvm_kernel::regions::{CountedLoop, CountedLoopLabels};

use super::layout;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::intrinsics::memset_inline;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Stores the storage-widened `v` into every slot of a fresh `count`-element
/// heap buffer.
///
/// A byte-replicable `fill_byte` (classified once by the caller) becomes one
/// `llvm.memset`, which at `-O0` beats the open-coded loop and is what
/// loop-idiom recognition would produce at `-O3`. Any other value takes the
/// element loop, whose counter has the width of `count`.
pub(super) fn fill_heap_buffer_with<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: Pointer<'ctx>,
    elem: &HirType,
    count: Int<'ctx>,
    v: Value<'ctx>,
    fill_byte: Option<Int<'ctx>>,
) -> Result<(), CodegenError> {
    if let Some(byte) = fill_byte {
        return emit_memset_fill(cg, buffer, elem, count, byte);
    }
    emit_loop_fill(cg, buffer, elem, count, v)
}

/// One `llvm.memset` of `byte` over `count * sizeof(elem)` bytes at `buffer`.
fn emit_memset_fill<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: Pointer<'ctx>,
    elem: &HirType,
    count: Int<'ctx>,
    byte: Int<'ctx>,
) -> Result<(), CodegenError> {
    // The buffer is a typed array of `elem`'s storage type, so it is at least
    // naturally aligned.
    let align = layout::elem_alignment(cg, elem)?;

    // Fold `count * sizeof(elem)` here: a type's `size_of` is a `ptrtoint`
    // constexpr, so naive emission leaves a `mul` LLVM folds only later.
    let static_elem_size = layout::elem_size_bytes(cg, elem);
    if let (Some(c), Some(s)) = (count.zero_extended(), static_elem_size) {
        let total = c.saturating_mul(s);
        // A small constant fill is forced inline (`@llvm.memset.inline`), never a
        // libc call; inline-vs-regular is emission policy, not semantics.
        if total <= limits::MEMCPY_INLINE_MAX_BYTES {
            memset_inline::emit_memset_inline(cg, buffer, byte, total, align)?;
        } else {
            let total_v = cg
                .ir()
                .const_exact(cg.types().int(IntBits::B64), i128::from(total))?;
            cg.memset_buffer(buffer, align.bytes(), byte, total_v)?;
        }
        return Ok(());
    }

    // A composite element or runtime count: the extent is a real `mul` against
    // the storage type's symbolic size.
    let storage = cg.mcg.type_mapper.array_elem_storage_type(elem)?;
    let elem_size = cg
        .ir()
        .type_size_i64(storage, labels::LL_ELEM_SIZE)
        .map_err(|_| internal_err(msg::FILL_HEAP_BUFFER_UNSIZED_ELEMENT))?;
    let i64_ty = elem_size.repr();
    // The multiply needs one width.
    let count_i64 = cg.ir().int_widen(
        count,
        i64_ty,
        Signedness::Unsigned,
        labels::LL_ARR_FILL_COUNT_I64,
    )?;
    let total_bytes = cg
        .ir()
        .int_mul(count_i64, elem_size, labels::LL_ARR_FILL_BYTES)?;
    cg.memset_buffer(buffer, align.bytes(), byte, total_bytes)?;
    Ok(())
}

/// The element loop for a value that is not a single byte pattern (an `i32`
/// whose top bytes differ from its low byte).
fn emit_loop_fill<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer: Pointer<'ctx>,
    elem: &HirType,
    count: Int<'ctx>,
    v: Value<'ctx>,
) -> Result<(), CodegenError> {
    let elem_ty = cg.mcg.type_mapper.array_elem_storage_type(elem)?;

    // The loop zeroes the counter slot on entry.
    let counter = cg.entry_slot(count.repr().into(), labels::LL_ARR_FILL_I)?;
    let walk = CountedLoop::open(
        &cg.ir(),
        counter,
        count,
        // An element count is never negative.
        Signedness::Unsigned,
        CountedLoopLabels {
            header: labels::LL_ARR_FILL_COND,
            body: labels::LL_ARR_FILL_BODY,
            latch: labels::LL_ARR_FILL_LATCH,
            exit: labels::LL_ARR_FILL_EXIT,
            iv: labels::LL_ARR_FILL_CUR,
            compare: labels::LL_ARR_FILL_CMP,
            next: labels::LL_ARR_FILL_NEXT,
        },
    )?;

    let iv = walk.iv();
    let inside = InBounds::assume_static(
        iv,
        "the counted loop's own header keeps the induction variable in 0..count, the element count the buffer was allocated for",
    );
    let gep = cg.ir().element_addr(
        ElemGep::Flat(elem_ty),
        buffer,
        iv,
        IndexProof::Bounded(inside),
        labels::LL_ARR_FILL_GEP,
    )?;
    cg.ir().store_at(gep, v)?;

    walk.close(&cg.ir())?;
    Ok(())
}

#[cfg(test)]
mod size_inclusion_tests {
    use axle_common::IntBits;
    use axle_hir::HirType;

    use axle_codegen_llvm_kernel::ir::Context;
    use axle_codegen_llvm_kernel::types::{FloatBits, Repr};

    use crate::hir_codegen::types::HirTypeMapper;

    /// The byte extent every array path emits (alloc request, memset length,
    /// folded GEP offset) is `HirType::storage_size_bytes`, the function sema's
    /// `alloc_routing` sizes the tier with. This pins that the size describes
    /// the LLVM type `array_elem_storage_type` builds the buffer from (`f32` is
    /// `float`, `Bool` is `i8` storage, `Char` is `i32`): a drifted row would
    /// size an `f32[N]` as `double`s with no other symptom.
    ///
    /// The *alignment* is not derived from this size but from the element's ABI
    /// alignment (`layout::elem_alignment`), which differs for a composite; the
    /// integration test `array_element_align_ir.rs` guards that end to end.
    #[test]
    fn test_element_layout_matches_sema_storage_size_bytes() {
        let ctx = Context::new();
        let mapper = HirTypeMapper::new(ctx.types());
        let ptr = ctx.types().pointer();
        let cases: [(HirType, Repr<'_>); 9] = [
            (HirType::I8, ctx.types().int(IntBits::B8).into()),
            (HirType::Bool, ctx.types().int(IntBits::B8).into()),
            (HirType::I16, ctx.types().int(IntBits::B16).into()),
            (HirType::I32, ctx.types().int(IntBits::B32).into()),
            (HirType::Char, ctx.types().int(IntBits::B32).into()),
            (HirType::F32, ctx.types().float(FloatBits::B32).into()),
            (HirType::I64, ctx.types().int(IntBits::B64).into()),
            (HirType::F64, ctx.types().float(FloatBits::B64).into()),
            (HirType::Ptr(None), ptr.into()),
        ];
        for (hir_ty, ll_ty) in &cases {
            let sema = hir_ty.storage_size_bytes();
            assert!(sema.is_some(), "test setup: sema must size {hir_ty:?}");
            assert_eq!(
                mapper
                    .array_elem_storage_type(hir_ty)
                    .expect("a primitive element type always maps to an LLVM type"),
                *ll_ty,
                "array_elem_storage_type diverges from the sized LLVM type for {hir_ty:?}"
            );
            // Integer widths are checkable, so cross-check them against the row.
            if let Some(t) = ll_ty.as_int() {
                assert_eq!(
                    Some(u64::from(t.bits().div_ceil(8))),
                    sema,
                    "the LLVM integer width contradicts storage_size_bytes for {hir_ty:?}"
                );
            }
        }
    }
}
