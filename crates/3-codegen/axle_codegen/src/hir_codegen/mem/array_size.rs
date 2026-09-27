//! The byte-size arithmetic behind every heap array allocation.
//!
//! One allocation's request is `header + count * sizeof(T)`, and getting it
//! wrong in the arithmetic — not in the allocator — is what turns a large count
//! into a heap-corruption primitive: the product wraps, the buffer is sized for
//! the wrapped total, the header still records the full `count`, and every
//! indexed write past the wrap runs outside the allocation. So the overflow
//! policy lives here, in one place, shared by every site that sizes such a
//! buffer — [`super::malloc_array`], the dynamic `T[]` literal, and the
//! teardown that recomputes the same total to hand `huge_free` its munmap
//! length:
//!
//! * a statically known count folds to a single literal through
//!   `checked_mul` / `checked_add` — LLVM rejects `mul` / `add` constant
//!   *expressions* in bitcode, so a const-count allocation must not emit one;
//! * a dynamic count emits the checked-arithmetic intrinsics
//!   (`@llvm.umul.with.overflow.i64` / `@llvm.uadd.with.overflow.i64`) and traps
//!   at the call site rather than wrapping — unless the caller's
//!   [`CountBound`] says the total is already known to fit.
//!
//! Entry invariant: the count reaching here is non-negative, and two
//! mechanisms hold it at the two moments the count becomes readable. A
//! constant count is refused by sema before codegen runs
//! (`hir_checks::allocation_count`: a negative one, and one whose total
//! overflows `u64`, which is the same hazard one step further out); a count
//! that is only a value at run time keeps the `count >= 0` guard
//! ([`super::malloc_array`]) ahead of the arithmetic. Reading it
//! zero-extended is therefore its true value either way.

use axle_common::{abi, IntBits};
use axle_hir::HirType;

use axle_codegen_kernel::ir::Int;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::aggregates::array::elem_size_bytes;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Sign-extend a `malloc<T>(count)` count to the i64 width used for the
/// byte-size arithmetic and the `i64` header slots; a no-op when it is
/// already i64.
///
/// **Signed, where [`super::index::gep`] widens an index from a sema stamp.**
/// The two are not one question wearing two hats. An index carries
/// [`axle_hir::IndexSignedness`], because a `zext` there is a claim about the
/// value that also feeds an `inbounds` GEP. A count carries no such stamp and
/// needs none: everything downstream reads the widened value as **unsigned**
/// (`Int::zero_extended`, `@llvm.umul.with.overflow.i64`), and sign-extension
/// is what keeps a negative count negative-shaped there — an enormous unsigned
/// operand the overflow intrinsic traps on. Zero-extending would turn `-1` into
/// a plausible count of `4294967295` and size a buffer for it.
pub(super) fn widen_count_to_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    count: Int<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    if count.repr() == i64_ty {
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
) -> Result<Int<'ctx>, CodegenError> {
    let ArraySize {
        count,
        elem,
        header,
        bound,
    } = size;
    let i64_ty = cg.types().int(IntBits::B64);
    let elem_size = elem_size_bytes(cg, elem);
    // A constant count is read *zero-extended* because the widened value is an
    // unsigned byte count everywhere downstream. That reading is only the
    // count's own value while the count is non-negative, which
    // `hir_checks::allocation_count` establishes for the constant case — it
    // refuses a negative one, and the total leaving `u64`, before codegen
    // runs. The runtime guard covers the other case: a count that is only a
    // value at run time, where nothing folds and the abort precedes this.
    if let (Some(count_const), Some(sz)) = (count.zero_extended(), elem_size) {
        let bytes = count_const
            .checked_mul(sz)
            .and_then(|data| data.checked_add(header))
            .ok_or_else(|| {
                internal_err(msg::malloc_array_size_overflow(count_const, sz, header))
            })?;
        return Ok(cg.ir().const_exact(i64_ty, i128::from(bytes))?);
    }
    let size_v = match elem_size {
        Some(sz) => cg.ir().const_exact(i64_ty, i128::from(sz))?,
        // A composite element has no byte size in the HIR view; the LLVM
        // storage type has one, and it is read as a literal off the layout
        // oracle rather than as `size_of()`'s constant expression. The `mul`
        // below is a genuine instruction either way, but a symbolic factor
        // makes the product unreadable to `Int::zero_extended`, so the
        // attributes downstream decline for a composite element and attach for
        // a scalar one.
        None => {
            let storage = cg.mcg.type_mapper.array_elem_storage_type(elem)?;
            cg.type_alloc_size_i64(storage)
                .ok_or_else(|| internal_err(msg::MALLOC_ARRAY_UNSIZED_ELEMENT))?
        }
    };
    // What is known about the count decides whether the checked pair plus its
    // panic block are dead weight — the decision itself is [`CountBound`]'s, so
    // the two callers that know something different about their count state it
    // rather than each open-coding when a bare product is safe.
    if bound.discharges_overflow(elem_size, header) {
        let product = cg
            .ir()
            .int_mul(count, size_v, labels::LL_ARR_SIZE_MUL_VAL)?;
        let header_v = cg.ir().const_exact(i64_ty, i128::from(header))?;
        return cg
            .ir()
            .int_add(product, header_v, labels::LL_ARR_SIZE_ADD_VAL)
            .map_err(CodegenError::from);
    }
    emit_checked_total_bytes(cg, count, size_v, Some(header))
}

/// One array allocation's byte-size inputs (CONV-014): they travel together from
/// the lowerer that holds the HIR node down to the arithmetic, and two of them are
/// `u64`-shaped.
pub(in crate::hir_codegen) struct ArraySize<'ctx, 'a> {
    /// The i64-widened element count.
    pub(in crate::hir_codegen) count: Int<'ctx>,
    /// The element type, whose storage size the request is built from.
    pub(in crate::hir_codegen) elem: &'a HirType,
    /// The tier's `[capacity|length]` prefix byte count.
    pub(in crate::hir_codegen) header: u64,
    /// What the caller knows about how large `count` can get.
    pub(in crate::hir_codegen) bound: CountBound,
}

/// What is known about an element count's magnitude, and with it whether
/// `count * sizeof(T) + header` needs its overflow trap.
///
/// A wrapping product is a heap-corruption primitive — the buffer is sized for
/// the wrapped total while the header records the full count, so every indexed
/// write past the wrap runs outside the allocation. The trap is therefore the
/// default, and each variant below is a reason it can be dropped, named at the
/// site that holds the reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) enum CountBound {
    /// Nothing proven about the count — keep the checked arithmetic. This is
    /// also what an un-run analysis leaves behind, so the cost of not knowing
    /// is two intrinsics and a branch, never a wrapped product.
    Unproven,
    /// The largest value sema proved `count` can take, read off the count node
    /// by `program::proven_count_ceiling`.
    Ceiling(u64),
    /// The count is a capacity read back out of a live `[capacity|length]`
    /// header. The allocation that wrote that capacity computed this same
    /// `count * sizeof(T) + header` through this same function and trapped
    /// rather than wrap, so the product cannot overflow on the way back — the
    /// header holds a capacity only because a total containing it already fit.
    HeaderRoundTrip,
}

impl CountBound {
    /// `true` when the total is known to fit in `u64`, so the bare product may
    /// be emitted in place of the checked pair.
    ///
    /// `Ceiling` answers the same question the constant-count path answers, one
    /// step weaker: if `ceiling * sizeof(T) + header` fits, so does every total
    /// the run can compute. It is decided by the same `checked_mul` /
    /// `checked_add` on the same `elem_size` the request is built from, so the
    /// two paths cannot disagree about what fits — and only when that size is
    /// statically known *to the HIR*, since widening it to the layout oracle's
    /// answer would decide the overflow question on a different number than the
    /// one sema measured.
    ///
    /// `HeaderRoundTrip` needs no element size: whatever size the recomputation
    /// uses is the size the paired allocation used, and that allocation already
    /// proved the total fits.
    fn discharges_overflow(self, elem_size: Option<u64>, header: u64) -> bool {
        match self {
            CountBound::Unproven => false,
            CountBound::Ceiling(hi) => match elem_size {
                Some(sz) => hi
                    .checked_mul(sz)
                    .and_then(|data| data.checked_add(header))
                    .is_some(),
                None => false,
            },
            CountBound::HeaderRoundTrip => true,
        }
    }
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
    count: Int<'ctx>,
    size_v: Int<'ctx>,
    header: Option<u64>,
) -> Result<Int<'ctx>, CodegenError> {
    use crate::hir_codegen::runtime_call::emit_runtime_guard;

    let i64_ty = cg.types().int(IntBits::B64);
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
    let (product, mul_ovf) = match size_v.zero_extended() {
        Some(1) => (count, cg.ir().const_bool(false)),
        _ => {
            let umul = cg.declare_shaped_fn(labels::LL_UMUL_OVF_I64, fn_ty)?;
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
            let header_v = cg.ir().const_exact(i64_ty, i128::from(hdr))?;
            let uadd = cg.declare_shaped_fn(labels::LL_UADD_OVF_I64, fn_ty)?;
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
            let bad = cg
                .ir()
                .cond_or(mul_ovf, add_ovf, labels::LL_ARR_SIZE_OVF_OR)?;
            (total, bad)
        }
    };
    emit_runtime_guard(
        cg,
        bad,
        labels::LL_ARR_SIZE_OVF_PANIC,
        labels::LL_ARR_SIZE_OVF_OK,
        labels::LL_ARR_SIZE_OVF_ABORT,
        abi::ARRAY_ALLOC_SIZE_OVERFLOW_MSG,
    )?;
    Ok(total)
}

#[cfg(test)]
mod tests {
    use axle_common::limits::ARRAY_HEADER_SIZE;

    use super::CountBound;

    /// The one that is not an optimisation: an unproven count must keep the
    /// checked pair, because a wrapped product under-allocates a buffer whose
    /// header still records the full count.
    #[test]
    fn test_discharges_overflow_unproven_count_keeps_the_guard() {
        assert!(!CountBound::Unproven.discharges_overflow(Some(8), ARRAY_HEADER_SIZE));
        assert!(!CountBound::Unproven.discharges_overflow(None, ARRAY_HEADER_SIZE));
    }

    #[test]
    fn test_discharges_overflow_small_ceiling_drops_the_guard() {
        assert!(CountBound::Ceiling(1023).discharges_overflow(Some(8), ARRAY_HEADER_SIZE));
    }

    /// A ceiling whose own product does not fit proves nothing about the run's:
    /// the guard stays rather than being dropped on a computation that itself
    /// overflowed.
    #[test]
    fn test_discharges_overflow_ceiling_whose_product_overflows_keeps_the_guard() {
        assert!(!CountBound::Ceiling(u64::MAX).discharges_overflow(Some(8), ARRAY_HEADER_SIZE));
        assert!(!CountBound::Ceiling(u64::MAX / 4).discharges_overflow(Some(8), ARRAY_HEADER_SIZE));
    }

    /// The header itself must be counted: a ceiling whose product fits exactly
    /// still overflows once the `[capacity|length]` prefix is added.
    #[test]
    fn test_discharges_overflow_ceiling_ignoring_the_header_keeps_the_guard() {
        assert!(!CountBound::Ceiling(u64::MAX).discharges_overflow(Some(1), ARRAY_HEADER_SIZE));
        assert!(CountBound::Ceiling(u64::MAX - ARRAY_HEADER_SIZE)
            .discharges_overflow(Some(1), ARRAY_HEADER_SIZE));
    }

    /// A composite element has no HIR-side storage size, and the ceiling was
    /// measured against one — so the two would be comparing different numbers.
    #[test]
    fn test_discharges_overflow_ceiling_without_an_element_size_keeps_the_guard() {
        assert!(!CountBound::Ceiling(4).discharges_overflow(None, ARRAY_HEADER_SIZE));
    }

    /// A capacity read back out of a header was written by an allocation that
    /// computed this same total and trapped rather than wrap — including for a
    /// composite element, whose size comes from the same layout oracle on both
    /// sides.
    #[test]
    fn test_discharges_overflow_header_round_trip_drops_the_guard() {
        assert!(CountBound::HeaderRoundTrip.discharges_overflow(Some(8), ARRAY_HEADER_SIZE));
        assert!(CountBound::HeaderRoundTrip.discharges_overflow(None, ARRAY_HEADER_SIZE));
    }
}
