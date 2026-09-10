//! Array-element layout: the byte size and alignment every array path
//! computes its extents from.
//!
//! One question, answered once: *how many bytes does one element of this
//! array occupy?* The alloc request, the memset / memcpy length, the
//! constant-folded GEP offset and the `align` attribute are all views of
//! that single number, so they are all read from here.
//!
//! Entry: a HIR element type. Exit: a byte size (or `None` when there is
//! no static one and the caller must emit the dynamic size expression),
//! plus the power-of-two alignment view of it.

use inkwell::types::BasicTypeEnum;

use axle_hir::HirType;

use crate::hir_codegen::ProgramCodegen;

/// Alignment claimed for an allocation whose element type carries no
/// static size (a record / fixed-array / vector element). LLVM widens
/// from the allocation's provenance when it can; the attribute claims
/// only what every allocator already guarantees.
pub(in crate::hir_codegen) const AGGREGATE_ALLOC_ALIGN: u32 = 1;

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
    match cg.mcg.type_mapper.array_elem_storage_type(elem).ok()? {
        BasicTypeEnum::PointerType(p) => Some(cg.abi_layout().abi_size(&p)),
        _ => None,
    }
}

/// Power-of-two alignment view of an element byte size. A primitive
/// scalar's natural alignment equals its byte size, and LLVM's `memset` /
/// `memcpy` alignment operand must be a power of two: every Axle scalar
/// (`i1/i8/i16/i32/i64`, `f32/f64`, pointer) sizes to `1/2/4/8`, so the
/// power-of-two filter is a mechanical guard, not a live case — an
/// unsized element, or a non-power-of-two width (never produced today),
/// falls back to [`AGGREGATE_ALLOC_ALIGN`] rather than handing LLVM an
/// invalid alignment.
pub(in crate::hir_codegen) fn align_for_size(size: Option<u64>) -> u32 {
    size.filter(|s| s.is_power_of_two())
        .map(|s| s as u32)
        .unwrap_or(AGGREGATE_ALLOC_ALIGN)
}

/// Natural memset / memcpy alignment (bytes) of an array element — the
/// [`align_for_size`] view of its [`elem_size_bytes`].
pub(in crate::hir_codegen) fn elem_align_bytes(cg: &ProgramCodegen<'_, '_>, elem: &HirType) -> u32 {
    align_for_size(elem_size_bytes(cg, elem))
}
