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

use axle_common::limits;
use axle_hir::HirType;

use axle_codegen_kernel::annotate;

use crate::hir_codegen::ctx::ProgramCodegen;

// The ceiling the kernel caps claims at, and the one Axle's tiers are built to
// meet, are stated in the two layers that own them (R-09); this is the only one
// that sees both. Were the kernel's the higher, an access through an arena or
// header-backed address would claim alignment that tier never gave it.
const _: () = assert!(annotate::MAX_CLAIMABLE_ALIGN == limits::ALLOCATION_ALIGN);

/// What a pointer's pointee is worth telling LLVM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) struct PointeeLayout {
    /// Bytes of live storage the pointer addresses.
    pub(in crate::hir_codegen) size: u64,
    /// The alignment the type asks for. Under opaque pointers LLVM has erased
    /// the pointee type, so unstated it assumes the worst and scalarises. The
    /// allocators honour it only up to [`limits::ALLOCATION_ALIGN`], and the
    /// kernel's `align` door caps what is filed at that ceiling
    /// ([`annotate::MAX_CLAIMABLE_ALIGN`]), so an over-aligned class is stated
    /// at what its storage has.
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
        // `HeapWeak` may already be freed and the rest are not pointer
        // wrappers over a class, so no byte count behind them is promised.
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Unit
        | HirType::String
        | HirType::Bool
        | HirType::Char
        | HirType::HeapWeak(_)
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::User(_)
        | HirType::TraitObject { .. }
        | HirType::TypeParam(_)
        | HirType::Error => None,
    }?;
    let st = cg.resolve_struct_type(class_id).ok()?;
    let abi = cg.abi_layout();
    let size = abi.abi_size(st);
    if size == 0 {
        return None;
    }
    Some(PointeeLayout {
        size,
        align: u64::from(abi.abi_alignment(st)),
    })
}
