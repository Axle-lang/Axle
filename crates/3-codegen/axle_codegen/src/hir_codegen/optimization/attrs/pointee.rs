//! What LLVM may assume about the memory behind an Axle pointer.
//!
//! `dereferenceable(n)` and `align(n)` describe the *pointee*, and are asked
//! on two positions — a parameter slot and the return slot — from the same
//! evidence. One copy, because the two must agree: a size derived one way
//! for a parameter and another for a return is two claims about one class,
//! and the one that overstates is undefined behaviour on the first
//! speculated load.
//!
//! Entry: an [`HirType`] the caller has already proven non-null — that stamp
//! is sema's and is read there, not here. Exit: the layout, or `None` when
//! the type names no class codegen can size.

use axle_hir::HirType;

use crate::hir_codegen::ctx::ProgramCodegen;

/// What a pointer's pointee is worth telling LLVM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) struct PointeeLayout {
    /// Bytes of live storage the pointer addresses.
    pub(in crate::hir_codegen) size: u64,
    /// The alignment the storage has. Under opaque pointers LLVM has erased
    /// the pointee type, so unstated it assumes the worst and scalarises;
    /// the allocators return storage aligned to at least the type's ABI
    /// alignment, so this is a sound lower bound.
    ///
    /// Reported as measured, including the trivial `0` / `1` that LLVM
    /// already assumes — whether a value is worth *stating* is the filing
    /// site's call, not the layout's.
    pub(in crate::hir_codegen) align: u64,
}

/// The layout behind `ty`, when it is a pointer wrapper over a live, sized
/// user class.
///
/// `weak` is excluded with every non-class type: its payload may already be
/// freed, so no byte count behind it is a promise codegen can make. A size
/// of zero says nothing rather than saying zero.
pub(in crate::hir_codegen) fn layout_of(
    cg: &ProgramCodegen<'_, '_>,
    ty: &HirType,
) -> Option<PointeeLayout> {
    let class_id = match ty {
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::Borrow(_)
        | HirType::ArenaRef(_, _) => ty.peel_class_id(),
        _ => None,
    }?;
    let st = cg.resolve_struct_type(class_id).ok()?;
    let abi = cg.abi_layout();
    let size = abi.abi_size(&st);
    if size == 0 {
        return None;
    }
    Some(PointeeLayout {
        size,
        align: u64::from(abi.abi_alignment(&st)),
    })
}
