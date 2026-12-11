//! What LLVM may assume about the memory behind an Axle pointer.
//!
//! `dereferenceable(n)` and `align(n)` describe the *pointee* and are asked on
//! a parameter slot and the return slot from the same evidence: one copy, since
//! two sizes for one class would make the overstating one undefined behaviour
//! on the first speculated load.
//!
//! Entry: an [`HirType`] the caller has already proven non-null — that stamp
//! is sema's and is read there, not here. Exit: the layout, or `None` when
//! the type names no class codegen can size.

use axle_common::limits;
use axle_hir::HirType;

use axle_codegen_llvm_kernel::annotate;

use crate::hir_codegen::ctx::ProgramCodegen;

// The kernel's claim ceiling and the one Axle's tiers meet live in the two
// layers that own them; only here are both visible. Were the kernel's higher,
// an arena or header-backed access would claim alignment its tier never gave.
const _: () = assert!(annotate::MAX_CLAIMABLE_ALIGN == limits::ALLOCATION_ALIGN);

/// What a pointer's pointee is worth telling LLVM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) struct PointeeLayout {
    /// Bytes of live storage the pointer addresses.
    pub(in crate::hir_codegen) size: u64,
    /// The alignment the type asks for. Under opaque pointers LLVM has erased
    /// the pointee, so unstated it assumes the worst and scalarises. Allocators
    /// honour it only up to [`limits::ALLOCATION_ALIGN`], which the kernel's
    /// `align` door caps at ([`annotate::MAX_CLAIMABLE_ALIGN`]). Reported as
    /// measured, trivial `0` / `1` included: whether it is worth *stating* is
    /// the filing site's call.
    pub(in crate::hir_codegen) align: u64,
}

/// The layout behind `ty`, when it is a pointer wrapper over a live, sized user
/// class. `weak` is excluded with every non-class type, its payload possibly
/// freed; a size of zero says nothing rather than saying zero.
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
        HirType::Bounded { .. }
        | HirType::I8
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
