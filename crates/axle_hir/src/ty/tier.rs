//! Storage tier classification shared by sema and codegen.
//!
//! The compiler picks one of four storage tiers for every
//! allocation : stack, arena, heap (owned), or heap (shared,
//! refcounted). The decision is encoded in two complementary
//! places of the HIR :
//!
//! - **On the producing expression** — each `HirExprKind::*Alloc`
//!   variant pins the tier of a fresh allocation site
//!   (`StackAlloc` / `ArenaAlloc` / `HeapAlloc` / `SharedAlloc`).
//! - **On the carried type** — wrapper variants on `HirType`
//!   record where an existing value lives once it has crossed
//!   a binding boundary (`HeapOwned<T>`, `HeapShared<T>`,
//!   `ArenaRef<T, …>`). `Borrow<T>` is not a storage pin — a
//!   borrow can point at any of the four tiers — and stays a
//!   `None` on [`HirType::type_tier`].
//!
//! Sharing one enum across both axes lets callers branch on the
//! tier exhaustively (compiler-enforced) instead of nesting
//! `match HirExprKind` / `match HirType` arms. Adding a fifth
//! tier later means one new enum variant and a compile error
//! at every site that decides on the tier.

use crate::expr::{HirExpr, HirExprKind};
use crate::ids::TypeId;
use crate::ty::HirType;

/// Storage tier of a value in the Axle memory model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tier {
    /// LLVM `alloca` in the function's entry block. Reclaimed at
    /// frame pop ; lifetime tied to the surrounding function.
    Stack,
    /// Thread-local bump allocator. Reclaimed by
    /// `axle_arena_reset` at function exit (or
    /// `axle_arena_reset_to_mark` at a per-loop boundary).
    Arena,
    /// Owned heap allocation (libc `malloc` or
    /// `__axle_runtime_huge_alloc`). Single-owner ; freed
    /// explicitly via `libc::free` and the user destructor when
    /// the binding goes out of scope.
    Heap,
    /// Refcounted heap allocation (`axle_shared_alloc` + 16-byte
    /// header). Freed by `axle_shared_free` once the strong count
    /// reaches zero.
    Shared,
}

impl HirExpr {
    /// `Some(tier)` when `self` is an allocation expression — the
    /// fresh allocation's storage tier. `None` for every other
    /// expression kind.
    pub fn alloc_tier(&self) -> Option<Tier> {
        #[allow(clippy::wildcard_enum_match_arm)]
        match &self.kind {
            HirExprKind::StackAlloc(_) => Some(Tier::Stack),
            HirExprKind::ArenaAlloc(_) => Some(Tier::Arena),
            HirExprKind::HeapAlloc(_) => Some(Tier::Heap),
            HirExprKind::SharedAlloc(_) => Some(Tier::Shared),
            _ => None,
        }
    }

    /// `Some(ty)` when `self` is a `new`-allocation whose constructor may
    /// run — the allocated type, across all four storage tiers. `None` for
    /// every other expression. Covers exactly the alloc-variant set of
    /// [`Self::alloc_tier`]; the two MUST stay in lock-step when an
    /// allocation variant is added (a missed edge here silently swallows a
    /// throwing constructor's exception in `may_throw`).
    pub fn allocation_ctor_type(&self) -> Option<TypeId> {
        #[allow(clippy::wildcard_enum_match_arm)]
        match &self.kind {
            HirExprKind::StackAlloc(a)
            | HirExprKind::HeapAlloc(a)
            | HirExprKind::SharedAlloc(a) => Some(a.ty),
            HirExprKind::ArenaAlloc(a) => Some(a.ty),
            _ => None,
        }
    }
}

impl HirType {
    /// `Some(tier)` for wrapper types that pin storage to a tier
    /// (`HeapOwned`, `HeapShared`, `ArenaRef`). `None` for every
    /// other type — including `Borrow<T>`, which is a non-owning
    /// view that can target any tier.
    pub fn type_tier(&self) -> Option<Tier> {
        match self {
            HirType::HeapOwned(_) => Some(Tier::Heap),
            HirType::HeapShared(_) => Some(Tier::Shared),
            HirType::ArenaRef(..) => Some(Tier::Arena),
            HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
            | HirType::Unit
            | HirType::String
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Task(_)
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TypeParam(_)
            | HirType::Error => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expr::HirAllocation;
    use crate::{HirNodeId, TypeId};
    use axle_diagnostics::Span;

    fn dummy_alloc(kind_ctor: impl Fn(HirAllocation) -> HirExprKind) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 0),
            HirType::Unit,
            kind_ctor(HirAllocation {
                ty: TypeId::new(0),
                args: vec![],
                strategy: crate::HirAllocStrategy::default(),
            }),
        )
    }

    #[test]
    fn alloc_tier_matches_variant() {
        assert_eq!(
            dummy_alloc(HirExprKind::StackAlloc).alloc_tier(),
            Some(Tier::Stack)
        );
        assert_eq!(
            dummy_alloc(HirExprKind::HeapAlloc).alloc_tier(),
            Some(Tier::Heap)
        );
        assert_eq!(
            dummy_alloc(HirExprKind::SharedAlloc).alloc_tier(),
            Some(Tier::Shared)
        );
    }

    #[test]
    fn non_alloc_expression_has_no_tier() {
        let e = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 0),
            HirType::I32,
            HirExprKind::IntLiteral(7),
        );
        assert_eq!(e.alloc_tier(), None);
    }

    #[test]
    fn type_tier_pins_wrapper_kinds() {
        assert_eq!(
            HirType::HeapOwned(Box::new(HirType::I32)).type_tier(),
            Some(Tier::Heap)
        );
        assert_eq!(
            HirType::HeapShared(Box::new(HirType::I32)).type_tier(),
            Some(Tier::Shared)
        );
        assert_eq!(HirType::Borrow(Box::new(HirType::I32)).type_tier(), None);
        assert_eq!(HirType::I32.type_tier(), None);
    }
}
