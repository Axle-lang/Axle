//! Array-element layout: the byte size and alignment every array path
//! computes its extents from.
//!
//! Two questions, answered once each: *how many bytes does one element of this
//! array occupy?* and *what alignment does it carry?* The alloc request, the
//! memset / memcpy length and the constant-folded GEP offset are views of the
//! size; the `align` operand of the allocation and of every bulk op through the
//! buffer is the alignment. Reading them from one place is what keeps them from
//! drifting apart.
//!
//! Entry: a HIR element type. Exit: a byte size (or `None` when there is no
//! static one and the caller must emit the dynamic size expression), and the
//! [`ProvenAlignment`] proof the element is entitled to claim.

use axle_common::limits::{ALLOCATION_ALIGN, UNNAMED_ELEMENT_ALIGN};
use axle_hir::HirType;

use axle_codegen_kernel::annotate::ProvenAlignment;

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;

/// Static byte size of one array element.
///
/// [`HirType::storage_size_bytes`] first: that is the byte count sema's
/// `alloc_routing` sized the allocation tier with, so a folded request
/// can never disagree with the tier that was chosen for it (CONV-001).
///
/// Sema leaves the pointer-shaped element types (`string`, `own<T>`,
/// `Shared<T>`, a class element) unsized, which routes every one of them
/// to the plain libc tier — no size-driven decision was taken there, so
/// there is nothing for a second opinion to drift from. Their width is
/// read off the module's own pinned data layout, so the extent still
/// folds to a literal instead of a symbolic `ptrtoint sizeof` constant
/// expression that survives in the IR below `-O1`.
///
/// A composite element (record / fixed array / vector) stays unsized:
/// its LLVM layout may still be opaque here, and the dynamic emission
/// path handles it.
pub(in crate::hir_codegen) fn elem_size_bytes(
    cg: &ProgramCodegen<'_, '_>,
    elem: &HirType,
) -> Option<u64> {
    if let Some(size) = elem.storage_size_bytes() {
        return Some(size);
    }
    let storage = cg.mcg.type_mapper.array_elem_storage_type(elem).ok()?;
    let p = storage.as_pointer()?;
    Some(cg.abi_layout().abi_size(p))
}

/// Natural memset / memcpy / allocation alignment of an array element, read
/// off its **ABI alignment** rather than off its byte size, and returned as the
/// proof an address computed from the buffer may state.
///
/// A scalar's alignment happens to equal its size, which is why a size-derived
/// view reads as correct for every primitive — but a composite's does not.
/// Three `i32` fields are 12 bytes and 4-aligned; an element of 48 bytes is
/// 8-aligned. Deriving from the size claimed `align 1` for both, which is sound
/// and costs the allocation, every `memset` and `memcpy` through the buffer,
/// and every load or store LLVM could otherwise widen. It also handed LLVM a
/// non-power-of-two operand for the 12-byte case, which its intrinsics reject.
///
/// Clamped to [`ALLOCATION_ALIGN`] — the alignment every allocating tier
/// guarantees — because a type's ABI alignment can exceed it: an `f64x4`
/// element is 32-aligned, and the header-prefixed buffers these values live in
/// come from `malloc`, which promises 16. Claiming the type's alignment
/// unclamped would be an over-claim the way the old `align 1` was an
/// under-claim.
///
/// The proof is minted **here**, where the alignment is decided, and the callers
/// carry it: a site that wants the scalar for a `set_alignment` reads
/// [`ProvenAlignment::bytes`], and none of them re-proves it.
///
/// [`UNNAMED_ELEMENT_ALIGN`] is the answer only when the element's LLVM type
/// cannot be named here at all — the one case where nothing is known about the
/// buffer.
pub(in crate::hir_codegen) fn elem_alignment(
    cg: &ProgramCodegen<'_, '_>,
    elem: &HirType,
) -> Result<ProvenAlignment, CodegenError> {
    let bytes = match cg.mcg.type_mapper.array_elem_storage_type(elem) {
        // The alignment of the storage type itself, not of a pointer to it:
        // a composite element maps to a struct, and asking a pointer-shaped
        // question of it would answer `None` and fall back to 1 for exactly the
        // elements whose alignment differs from their size.
        Ok(storage) => cg.abi_layout().abi_alignment(storage).min(ALLOCATION_ALIGN),
        Err(_) => UNNAMED_ELEMENT_ALIGN,
    };
    Ok(ProvenAlignment::claim(bytes)?)
}

#[cfg(test)]
mod tests {
    use axle_hir::HirAllocStrategy;

    use super::*;
    use crate::hir_codegen::alloc::tier_resolver::resolve_tier;

    /// Every tier that backs a headered buffer keeps the base claim: the
    /// header it lays ahead of the elements is a whole number of claimed units,
    /// so the first element is as aligned as the base.
    #[test]
    fn test_headered_buffer_align_header_keeps_base_claim_in_every_heap_tier() {
        for strategy in [
            HirAllocStrategy::LibcMalloc,
            HirAllocStrategy::LibcCalloc,
            HirAllocStrategy::HugeAlloc,
            HirAllocStrategy::HugeCalloc,
            HirAllocStrategy::SharedAlloc,
        ] {
            let ops = resolve_tier(strategy).expect("a heap tier resolves");
            assert_eq!(
                ops.header_size % u64::from(ALLOCATION_ALIGN),
                0,
                "{strategy:?}"
            );
        }
    }

    /// A tier that owns no heap buffer has no header to claim over, so it is
    /// refused rather than given the headered claim.
    #[test]
    fn test_headered_buffer_align_storage_only_tier_is_refused() {
        assert!(resolve_tier(HirAllocStrategy::StackAlloca).is_err());
    }
}
