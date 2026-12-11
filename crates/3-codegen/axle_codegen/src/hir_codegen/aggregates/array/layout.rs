//! Array-element layout: the byte size and alignment every array path computes
//! its extents from. The alloc request, the memset / memcpy length and the
//! folded GEP offset are views of the size; the `align` operand of the
//! allocation and of every bulk op is the alignment. One source for each keeps
//! them from drifting.
//!
//! Entry: a HIR element type. Exit: a byte size (`None` when there is no static
//! one and the caller emits the dynamic size expression), and the
//! [`ProvenAlignment`] the element is entitled to claim.

use axle_common::limits::{ALLOCATION_ALIGN, UNNAMED_ELEMENT_ALIGN};
use axle_hir::HirType;

use axle_codegen_llvm_kernel::annotate::ProvenAlignment;

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;

/// Static byte size of one array element, `None` for a composite.
///
/// [`HirType::storage_size_bytes`] comes first: it is the size sema's
/// `alloc_routing` sized the tier with, so a folded request cannot disagree with
/// the tier chosen for it. Pointer-shaped elements (`string`, `own<T>`,
/// `Shared<T>`, a class) are unsized there and take the libc tier; their width
/// comes from the module's data layout so the extent folds to a literal
/// instead of a `ptrtoint sizeof` constant expression. A composite stays
/// unsized because its LLVM layout may be opaque; the dynamic path handles
/// it.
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

/// The alignment an address into an array buffer may claim, from the element's
/// **ABI alignment**, for allocation, memset and memcpy.
///
/// Not derived from the size: a scalar's alignment equals its size but a
/// composite's does not (three `i32` fields are 12 bytes, 4-aligned), and a
/// size-derived claim would give the intrinsics a non-power-of-two or lose
/// accesses LLVM could widen.
///
/// Clamped to [`ALLOCATION_ALIGN`], what every allocating tier guarantees: an
/// `f64x4` element is 32-aligned but its buffer comes from `malloc`, so the
/// unclamped claim would over-claim.
///
/// [`UNNAMED_ELEMENT_ALIGN`] applies only when the element's LLVM type cannot be
/// named, where nothing is known about the buffer.
pub(in crate::hir_codegen) fn elem_alignment(
    cg: &ProgramCodegen<'_, '_>,
    elem: &HirType,
) -> Result<ProvenAlignment, CodegenError> {
    let bytes = match cg.mcg.type_mapper.array_elem_storage_type(elem) {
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
