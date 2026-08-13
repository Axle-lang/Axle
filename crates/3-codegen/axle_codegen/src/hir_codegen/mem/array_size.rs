//! The byte-size arithmetic behind every heap array allocation.
//!
//! One allocation's request is `header + count * sizeof(T)`, and getting it
//! wrong in the arithmetic — not in the allocator — is what turns a large count
//! into a heap-corruption primitive: the product wraps, the buffer is sized for
//! the wrapped total, the header still records the full `count`, and every
//! indexed write past the wrap runs outside the allocation. So the overflow
//! policy lives here, in one place, shared by both heap-array paths
//! ([`super::malloc_array`] and the dynamic `T[]` literal):
//!
//! * a statically known count folds to a single literal through
//!   `checked_mul` / `checked_add` — LLVM rejects `mul` / `add` constant
//!   *expressions* in bitcode, so a const-count allocation must not emit one;
//! * a dynamic count emits the checked-arithmetic intrinsics
//!   (`@llvm.umul.with.overflow.i64` / `@llvm.uadd.with.overflow.i64`) and traps
//!   at the call site rather than wrapping.
//!
//! Entry invariant: the count reaching here is non-negative — the `count >= 0`
//! guard ([`super::malloc_array`]) runs ahead of it — so reading it
//! zero-extended is its true value.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::aggregates::array::elem_size_bytes;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_hir::HirType;
use inkwell::values::IntValue;

/// Sign-extend a `malloc<T>(count)` count to the i64 width used for the
/// byte-size arithmetic and the `i64` header slots; a no-op when it is
/// already i64.
pub(super) fn widen_count_to_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    count: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    if count.get_type() == i64_ty {
        return Ok(count);
    }
    Ok(cg
        .ir()
        .int_s_extend(count, i64_ty, labels::LL_ARR_COUNT_I64)?)
}

/// `header + count * sizeof(elem)`, as an i64 value, where `header` is
/// the tier's `[capacity|length]` prefix byte count (`resolve_tier`'s
/// `header_size`).
///
/// When both the count and the element storage size are statically
/// known the whole byte count folds to one literal: LLVM rejects
/// `mul` / `add` *constant expressions* in bitcode, so a const-count
/// allocation (the common stdlib case, e.g. the HashMap ctor's
/// `malloc<i8>(32)`) must not emit a constexpr. A dynamic count emits
/// real instructions — one operand is a runtime value, so nothing
/// folds to a constexpr.
///
/// The element size is `elem`'s own [`HirType::storage_size_bytes`] —
/// the byte count sema's `alloc_routing` sized the tier with, so the
/// request can never disagree with the tier it was routed to (CONV-001).
/// An element type with no storage size (composite / user) falls back to
/// the LLVM storage type's symbolic `size_of()`.
pub(in crate::hir_codegen) fn array_total_bytes<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    size: ArraySize<'ctx, '_>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let ArraySize {
        count,
        elem,
        header,
        count_ceiling,
    } = size;
    let i64_ty = cg.context.i64_type();
    let elem_size = elem_size_bytes(cg, elem);
    // A *constant* count reaching here is sema-proven non-negative
    // (a negative literal carries the runtime guard, which aborts
    // ahead of this), so reading it zero-extended is the correct
    // unsigned byte count — a zero count folds to the header size, a
    // valid empty buffer; `checked_mul`/`checked_add` abort on the
    // (unreachable) overflow rather than wrap.
    if let (Some(count_const), Some(sz)) = (count.get_zero_extended_constant(), elem_size) {
        let bytes = count_const
            .checked_mul(sz)
            .and_then(|data| data.checked_add(header))
            .ok_or_else(|| internal_err(msg::MALLOC_ARRAY_SIZE_OVERFLOW))?;
        return Ok(i64_ty.const_int(bytes, false));
    }
    let size_v = match elem_size {
        Some(sz) => i64_ty.const_int(sz, false),
        // A composite element has no byte size in the HIR view; the LLVM
        // storage type has one, and it is read as a literal off the layout
        // oracle rather than as `size_of()`'s constant expression. The `mul`
        // below is a genuine instruction either way, but a symbolic factor
        // makes the product unreadable to `get_zero_extended_constant`, so the
        // attributes downstream decline for a composite element and attach for
        // a scalar one.
        None => {
            let storage = cg.mcg.type_mapper.array_elem_storage_type(elem)?;
            cg.value_alloc_size_i64(storage)
                .ok_or_else(|| internal_err(msg::MALLOC_ARRAY_UNSIZED_ELEMENT))?
        }
    };
    // A *proven ceiling* on the count answers the same question the constant does,
    // one step weaker: if `ceiling * sizeof(T) + header` fits, then so does every
    // total the run can actually compute, and the checked-arithmetic pair plus its
    // panic block are dead weight. The same `checked_mul` / `checked_add` decide
    // it, on the same element size the request is built from, so the two paths
    // cannot disagree about what fits.
    //
    // Only when the element size is statically known *to the HIR*: the ceiling
    // test compares against the same width the request was built from, and
    // widening it to the layout oracle's answer would decide the overflow
    // question on a different number than the one sema measured.
    if let (Some(hi), Some(sz)) = (count_ceiling, elem_size) {
        let fits = hi
            .checked_mul(sz)
            .and_then(|data| data.checked_add(header))
            .is_some();
        if fits {
            let product = cg
                .ir()
                .int_mul(count, size_v, labels::LL_ARR_SIZE_MUL_VAL)?;
            let header_v = i64_ty.const_int(header, false);
            return cg
                .ir()
                .int_add(product, header_v, labels::LL_ARR_SIZE_ADD_VAL)
                .map_err(CodegenError::from);
        }
    }
    emit_checked_total_bytes(cg, count, size_v, Some(header))
}

/// One array allocation's byte-size inputs (CONV-014): they travel together from
/// the lowerer that holds the HIR node down to the arithmetic, and two of them are
/// `u64`-shaped.
pub(in crate::hir_codegen) struct ArraySize<'ctx, 'a> {
    /// The i64-widened element count.
    pub(in crate::hir_codegen) count: IntValue<'ctx>,
    /// The element type, whose storage size the request is built from.
    pub(in crate::hir_codegen) elem: &'a HirType,
    /// The tier's `[capacity|length]` prefix byte count.
    pub(in crate::hir_codegen) header: u64,
    /// The largest value sema proved `count` can take, read off the count node by
    /// `read::proven_count_ceiling`. `None` — no proof, or no HIR node to read —
    /// keeps the checked arithmetic, so an un-run analysis costs two intrinsics
    /// and a branch and never a wrapped product.
    pub(in crate::hir_codegen) count_ceiling: Option<u64>,
}

/// Dynamic-count byte size `count * sizeof(T) (+ header)`, computed with
/// the checked-arithmetic intrinsics (`@llvm.umul.with.overflow.i64` /
/// `@llvm.uadd.with.overflow.i64`) so a wrapping product aborts at the
/// call site instead of under-allocating. `header` is the prefix byte
/// count to add (`Some(ARRAY_HEADER_SIZE)` for the `[cap|len]`-prefixed
/// `malloc<T>(n)` buffer, `None` for a raw header-less data buffer).
///
/// `count` is the non-negative element count (the `count >= 0` guard
/// runs ahead of this, so its unsigned interpretation is its true
/// value) and `size_v` the element storage size. Without this guard a
/// large runtime
/// `count` wraps the i64 product to a small value, the buffer is sized
/// for that wrapped total while the header records the full `count`, and
/// every subsequent indexed write runs past the allocation — silent heap
/// corruption. The const-count path folds with `checked_mul`/`checked_add`
/// (above); this is its dynamic-count twin, shared by both heap-array
/// allocation paths so the overflow policy lives in one place.
pub(in crate::hir_codegen) fn emit_checked_total_bytes<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    count: IntValue<'ctx>,
    size_v: IntValue<'ctx>,
    header: Option<u64>,
) -> Result<IntValue<'ctx>, CodegenError> {
    use crate::hir_codegen::runtime_call::emit_runtime_guard;

    let i64_ty = cg.context.i64_type();
    // The `{ i64, i1 }(i64, i64)` signature both intrinsics share. Built by the
    // kernel so the struct shape is stated once; declaring against it stays here,
    // since the declaration is module state the `FnBuilder` does not hold.
    let fn_ty = cg.ir().overflow_intrinsic_type(i64_ty);

    // product = count * sizeof(T), with the overflow bit. A one-byte element
    // needs neither: `count * 1` is `count`, and it cannot overflow whatever
    // `count` holds — so the intrinsic, its overflow bit, and (header-less) the
    // whole guard branch it feeds are emitted for a product that does not exist.
    // Every `u8[]` / `bool[]` buffer takes this path, and `-O0` runs no
    // instcombine to notice afterwards.
    let (product, mul_ovf) = match size_v.get_zero_extended_constant() {
        Some(1) => (count, cg.ir().const_bool(false)),
        _ => {
            let umul = cg.declare_runtime_fn(labels::LL_UMUL_OVF_I64, fn_ty)?;
            cg.ir().call_overflow_intrinsic(
                umul,
                count,
                size_v,
                labels::LL_ARR_SIZE_MUL,
                labels::LL_ARR_SIZE_MUL_VAL,
                labels::LL_ARR_SIZE_MUL_OVF,
            )?
        }
    };

    // total = product + header, with the overflow bit (header-less
    // buffers skip the add and trap on the multiply alone).
    let (total, bad) = match header {
        None => (product, mul_ovf),
        Some(hdr) => {
            let header_v = i64_ty.const_int(hdr, false);
            let uadd = cg.declare_runtime_fn(labels::LL_UADD_OVF_I64, fn_ty)?;
            let (total, add_ovf) = cg.ir().call_overflow_intrinsic(
                uadd,
                product,
                header_v,
                labels::LL_ARR_SIZE_ADD,
                labels::LL_ARR_SIZE_ADD_VAL,
                labels::LL_ARR_SIZE_ADD_OVF,
            )?;
            // Abort if either step overflowed: an under-sized buffer is a
            // heap-corruption primitive, so it must trap, not wrap.
            let bad = cg.ir().or(mul_ovf, add_ovf, labels::LL_ARR_SIZE_OVF_OR)?;
            (total, bad)
        }
    };
    emit_runtime_guard(
        cg,
        bad,
        labels::LL_ARR_SIZE_OVF_PANIC,
        labels::LL_ARR_SIZE_OVF_OK,
        labels::LL_ARR_SIZE_OVF_ABORT,
        axle_common::abi::ARRAY_ALLOC_SIZE_OVERFLOW_MSG,
    )?;
    Ok(total)
}
