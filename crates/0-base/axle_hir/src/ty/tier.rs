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
//! - **On the carried type** — wrapper variants on [`HirType`]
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

use crate::ty::HirType;

/// Storage tier of a value in the Axle memory model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tier {
    /// LLVM `alloca` in the function's entry block. Reclaimed at
    /// frame pop ; lifetime tied to the surrounding function.
    Stack,
    /// Thread-local bump allocator. Reclaimed by
    /// `axle_arena_reset_to_mark` at function exit, and at a
    /// per-loop-iteration boundary when sema stamps one.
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

impl HirType {
    /// The tier this **type** names, which is not always the tier the value
    /// ends up in.
    ///
    /// `Some(tier)` for the wrapper types that spell one (`HeapOwned`,
    /// `HeapShared`, `ArenaRef`); `None` for every other type — including
    /// `Borrow<T>`, a non-owning view that can target any tier.
    ///
    /// # What this cannot answer
    ///
    /// **Where a value actually lives.** The escape passes rewrite the
    /// allocation *node* — a `HeapAlloc` becomes a `StackAlloc` or an
    /// `ArenaAlloc` — and deliberately leave the annotation alone, because
    /// codegen dispatches on the node's kind and rewriting the type would churn
    /// every reader of it for nothing. So a value promoted to the arena still
    /// types as `HeapOwned<T>`, and that is the dominant case: an auto-promoted
    /// arena value is the one this answers `Heap` for.
    ///
    /// A caller deciding **what to emit** must therefore read the node
    /// ([`crate::HirExpr::alloc_tier`]), never this. A caller merely *describing* a
    /// declaration to a human — the LSP's hover is the one in the tree — may
    /// read it, as long as it says "the type says" and not "the value is".
    pub fn type_tier(&self) -> Option<Tier> {
        match self {
            HirType::HeapOwned(_) => Some(Tier::Heap),
            HirType::HeapShared(_) => Some(Tier::Shared),
            HirType::ArenaRef(..) => Some(Tier::Arena),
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
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::ArenaId;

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

    #[test]
    fn test_type_tier_arena_ref_pins_arena_and_nullable_wrapper_does_not() {
        let arena = HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0));
        assert_eq!(arena.type_tier(), Some(Tier::Arena));
        let nullable_owned =
            HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::I32))));
        assert_eq!(nullable_owned.type_tier(), None);
        assert_eq!(HirType::HeapWeak(Box::new(HirType::I32)).type_tier(), None);
    }

    /// The tier a type names is its outermost wrapper; an inner shape does not
    /// override it.
    #[test]
    fn test_type_tier_reads_the_outermost_wrapper_only() {
        let nested = HirType::HeapOwned(Box::new(HirType::HeapShared(Box::new(HirType::I32))));
        assert_eq!(nested.type_tier(), Some(Tier::Heap));
    }
}
