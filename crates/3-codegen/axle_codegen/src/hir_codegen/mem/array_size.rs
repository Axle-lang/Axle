//! The byte-size arithmetic behind every heap array allocation.
//!
//! One request is `header + count * sizeof(T)`. A wrapped product is a
//! heap-corruption primitive: the buffer is sized for the wrapped total while
//! the header records the full `count`, so indexed writes past the wrap run
//! outside the allocation. The overflow policy therefore lives here, shared by
//! [`super::new_array`], the dynamic `T[]` literal and the teardown that
//! recomputes the total for `huge_free`:
//!
//! * a statically known count folds to one literal through `checked_mul` /
//!   `checked_add`, because LLVM rejects `mul` / `add` constant *expressions* in
//!   bitcode;
//! * a dynamic count emits the checked intrinsics
//!   (`@llvm.umul.with.overflow.i64`, `@llvm.uadd.with.overflow.i64`) and traps
//!   at the call site, unless the caller's [`CountBound`] says the total fits.
//!
//! Entry invariant: the count is non-negative. A constant count is refused by
//! sema (`hir_checks::allocation_count`, also for a total overflowing `u64`); a
//! runtime count keeps the `count >= 0` guard ([`super::new_array`]) ahead of
//! the arithmetic. Reading it zero-extended is therefore its true value.

use axle_common::{abi, IntBits};
use axle_hir::HirType;

use axle_codegen_llvm_kernel::ir::Int;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::aggregates::array::elem_size_bytes;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Sign-extends a `new T[count]` count to the i64 of the byte-size arithmetic
/// and the header slots.
///
/// **Signed, unlike [`super::index::gep`]'s index widening**, which follows a
/// sema [`axle_hir::IndexSignedness`] because a `zext` there feeds an `inbounds`
/// GEP. A count has no such stamp and is read **unsigned** downstream, so
/// sign-extension keeps a negative count an enormous operand the overflow
/// intrinsic traps on, where zero-extending would turn `-1` into a plausible
/// `4294967295`.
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

/// `header + count * sizeof(elem)` as an i64, `header` being the tier's
/// `[capacity|length]` prefix byte count.
///
/// A static count and element size fold to one literal (the common stdlib case,
/// e.g. `new i8[32]`), since a constexpr `mul` / `add` is rejected in
/// bitcode; a dynamic count emits real instructions.
///
/// The element size is [`HirType::storage_size_bytes`], the size sema's
/// `alloc_routing` routed the tier with, so request and tier cannot disagree. A
/// composite or user element takes its width as a literal off the layout oracle
/// so a constant count folds; the overflow *ceiling* ([`CountBound`])
/// reads only a size [`elem_size_bytes`] knows statically (the HIR-side size, or
/// a pointer's data-layout width), never a composite's layout-oracle size.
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
    let size_v = match elem_size {
        Some(sz) => cg.ir().const_exact(i64_ty, i128::from(sz))?,
        // Read as a literal off the layout oracle so a constant count folds
        // through `Int::zero_extended` below.
        None => {
            let storage = cg.mcg.type_mapper.array_elem_storage_type(elem)?;
            cg.type_alloc_size_i64(storage)
                .ok_or_else(|| internal_err(msg::NEW_ARRAY_UNSIZED_ELEMENT))?
        }
    };
    // Zero-extended equals the count only while non-negative, which
    // `hir_checks::allocation_count` establishes; the runtime guard covers the rest.
    if let (Some(count_const), Some(sz)) = (count.zero_extended(), size_v.zero_extended()) {
        let bytes = count_const
            .checked_mul(sz)
            .and_then(|data| data.checked_add(header))
            .ok_or_else(|| internal_err(msg::new_array_size_overflow(count_const, sz, header)))?;
        return Ok(cg.ir().const_exact(i64_ty, i128::from(bytes))?);
    }
    // [`CountBound`] decides when the checked pair is dead weight, so callers
    // state what they know instead of open-coding when a bare product is safe.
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

/// One array allocation's byte-size inputs, travelling together from the lowerer
/// down to the arithmetic.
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

/// What is known about an element count's magnitude, hence whether
/// `count * sizeof(T) + header` needs its overflow trap. The trap is the default;
/// each other variant is a reason to drop it, named at the site holding it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) enum CountBound {
    /// Nothing proven: keep the checked arithmetic. An un-run analysis also lands
    /// here, so not knowing costs two intrinsics and a branch, never a wrapped
    /// product.
    Unproven,
    /// The largest value sema proved `count` can take, concluded by
    /// `array_count_check_downgrade` and stamped on the allocation as its
    /// `CountCeiling`.
    AtMost(u64),
    /// The count is a capacity read back out of a live `[capacity|length]`
    /// header. The allocation that wrote it computed this same total through this
    /// same function and trapped rather than wrap, so it cannot overflow on the
    /// way back.
    HeaderRoundTrip,
}

impl CountBound {
    /// Whether the total is known to fit in `u64`, so the bare product may
    /// replace the checked pair.
    ///
    /// `Ceiling` applies the same `checked_mul` / `checked_add` to the request's
    /// `elem_size`, and only when [`elem_size_bytes`] answers statically: a
    /// composite has no such size, and the layout oracle's answer for it would
    /// decide on a different number than sema measured.
    /// `HeaderRoundTrip` needs no size, the paired allocation having proved the
    /// total fits.
    fn discharges_overflow(self, elem_size: Option<u64>, header: u64) -> bool {
        match self {
            CountBound::Unproven => false,
            CountBound::AtMost(hi) => match elem_size {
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

/// `count * sizeof(T) (+ header)` through the checked intrinsics, so a wrapping
/// product aborts at the call site instead of under-allocating. `header` is
/// `Some(ARRAY_HEADER_SIZE)` for a `[cap|len]`-prefixed buffer, `None` for a raw
/// data buffer; `count` is non-negative and `size_v` the element storage size.
/// The constant-count path folds the same policy with `checked_mul` /
/// `checked_add`.
pub(in crate::hir_codegen) fn emit_checked_total_bytes<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    count: Int<'ctx>,
    size_v: Int<'ctx>,
    header: Option<u64>,
) -> Result<Int<'ctx>, CodegenError> {
    use crate::hir_codegen::runtime_call::{emit_runtime_guard, GuardLabels};

    let i64_ty = cg.types().int(IntBits::B64);
    // The `{ i64, i1 }(i64, i64)` signature both intrinsics share.
    let fn_ty = cg.ir().overflow_intrinsic_type(i64_ty);

    // A one-byte element (every `u8[]` / `bool[]`) cannot overflow, and `-O0`
    // runs no instcombine to remove the dead intrinsic and guard.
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

    // Header-less buffers skip the add and trap on the multiply alone.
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
            let bad = cg
                .ir()
                .cond_or(mul_ovf, add_ovf, labels::LL_ARR_SIZE_OVF_OR)?;
            (total, bad)
        }
    };
    emit_runtime_guard(
        cg,
        bad,
        GuardLabels {
            panic: labels::LL_ARR_SIZE_OVF_PANIC,
            ok: labels::LL_ARR_SIZE_OVF_OK,
            abort: labels::LL_ARR_SIZE_OVF_ABORT,
        },
        abi::ARRAY_ALLOC_SIZE_OVERFLOW_MSG,
    )?;
    Ok(total)
}

#[cfg(test)]
mod tests {
    use axle_common::limits::ARRAY_HEADER_SIZE;

    use super::CountBound;

    /// An unproven count must keep the checked pair: a wrapped product
    /// under-allocates a buffer whose header records the full count.
    #[test]
    fn test_discharges_overflow_unproven_count_keeps_the_guard() {
        assert!(!CountBound::Unproven.discharges_overflow(Some(8), ARRAY_HEADER_SIZE));
        assert!(!CountBound::Unproven.discharges_overflow(None, ARRAY_HEADER_SIZE));
    }

    #[test]
    fn test_discharges_overflow_small_ceiling_drops_the_guard() {
        assert!(CountBound::AtMost(1023).discharges_overflow(Some(8), ARRAY_HEADER_SIZE));
    }

    /// A ceiling whose own product overflows proves nothing, so the guard stays.
    #[test]
    fn test_discharges_overflow_ceiling_whose_product_overflows_keeps_the_guard() {
        assert!(!CountBound::AtMost(u64::MAX).discharges_overflow(Some(8), ARRAY_HEADER_SIZE));
        assert!(!CountBound::AtMost(u64::MAX / 4).discharges_overflow(Some(8), ARRAY_HEADER_SIZE));
    }

    /// The header counts: a ceiling whose product fits overflows once the
    /// `[capacity|length]` prefix is added.
    #[test]
    fn test_discharges_overflow_ceiling_ignoring_the_header_keeps_the_guard() {
        assert!(!CountBound::AtMost(u64::MAX).discharges_overflow(Some(1), ARRAY_HEADER_SIZE));
        assert!(CountBound::AtMost(u64::MAX - ARRAY_HEADER_SIZE)
            .discharges_overflow(Some(1), ARRAY_HEADER_SIZE));
    }

    /// A composite element has no HIR-side size, and the ceiling was measured
    /// against one, so the two would compare different numbers.
    #[test]
    fn test_discharges_overflow_ceiling_without_an_element_size_keeps_the_guard() {
        assert!(!CountBound::AtMost(4).discharges_overflow(None, ARRAY_HEADER_SIZE));
    }

    /// A capacity read back from a header was written by an allocation that
    /// computed this same total and trapped rather than wrap, composite elements
    /// included (the same layout oracle serves both sides).
    #[test]
    fn test_discharges_overflow_header_round_trip_drops_the_guard() {
        assert!(CountBound::HeaderRoundTrip.discharges_overflow(Some(8), ARRAY_HEADER_SIZE));
        assert!(CountBound::HeaderRoundTrip.discharges_overflow(None, ARRAY_HEADER_SIZE));
    }
}
