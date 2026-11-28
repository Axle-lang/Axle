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

use crate::expr::{HirExpr, HirExprKind, UnwindEdge};
use crate::ids::{FunctionId, TypeId};
use crate::ty::HirType;
use crate::verdict::AbandonedBlockRelease;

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

/// The parts of a `new`-allocation a pass rewrites in place, borrowed from
/// whichever payload the tier's variant carries.
struct AllocationSiteMut<'a> {
    args: &'a mut Vec<HirExpr>,
    unwind: &'a mut UnwindEdge,
}

impl Tier {
    /// The release that returns a block of this tier when the allocation owns
    /// it and its constructor raises.
    ///
    /// A heap block is the allocation's own to free, and a shared block goes
    /// back through the refcounted release because its payload carries a header
    /// the plain `free` would not match. The frame reclaims a stack slot and the
    /// arena rewinds, so neither has a release to owe.
    pub fn abandoned_block_release(self) -> AbandonedBlockRelease {
        match self {
            Tier::Heap => AbandonedBlockRelease::HeapFree,
            Tier::Shared => AbandonedBlockRelease::SharedRelease,
            Tier::Stack | Tier::Arena => AbandonedBlockRelease::Withheld,
        }
    }
}

impl HirExpr {
    /// `Some((tier, ctor_type))` when `self` is a `new`-allocation whose
    /// constructor may run — the fresh allocation's storage tier and its
    /// allocated type. `None` for every other expression (including
    /// `NewArray`, which allocates but runs no constructor).
    ///
    /// The single classifier both [`Self::alloc_tier`] and
    /// [`Self::allocation_ctor_type`] delegate to, so the tier and the
    /// ctor-type views can never drift apart. Enumerated with **no wildcard**:
    /// a new allocation `HirExprKind` variant breaks this match at compile
    /// time — a missed edge would silently swallow a throwing constructor's
    /// exception in `may_throw`.
    fn as_allocation(&self) -> Option<(Tier, TypeId, &[HirExpr], Option<FunctionId>)> {
        match &self.kind {
            HirExprKind::StackAlloc(a) => Some((Tier::Stack, a.ty, &a.args, a.ctor_fid)),
            HirExprKind::ArenaAlloc(a) => Some((Tier::Arena, a.ty, &a.args, a.ctor_fid)),
            // Not an allocation: it addresses storage that already exists.
            HirExprKind::Prefetch(_) => None,
            HirExprKind::HeapAlloc(a) => Some((Tier::Heap, a.ty, &a.args, a.ctor_fid)),
            HirExprKind::SharedAlloc(a) => Some((Tier::Shared, a.ty, &a.args, a.ctor_fid)),
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => None,
        }
    }

    /// `Some(tier)` when `self` is an allocation expression — the fresh
    /// allocation's storage tier. `None` for every other expression kind.
    pub fn alloc_tier(&self) -> Option<Tier> {
        self.as_allocation().map(|(tier, ..)| tier)
    }

    /// `Some(ty)` when `self` is a `new`-allocation whose constructor may
    /// run — the allocated type, across all four storage tiers. `None` for
    /// every other expression.
    pub fn allocation_ctor_type(&self) -> Option<TypeId> {
        self.as_allocation().map(|(_, ty, ..)| ty)
    }

    /// The constructor sema **resolved** for this site, when it stamped one —
    /// a class may declare several, and every consumer of the edge must reach
    /// the one the site runs rather than the class's first. `None` for every
    /// other expression, and for a `new` whose class declares no constructor
    /// of its own: the ancestor's is the caller's to resolve, from the type
    /// [`HirExpr::allocation_ctor_type`] returns.
    pub fn allocation_ctor_fid(&self) -> Option<FunctionId> {
        self.as_allocation().and_then(|(_, _, _, fid)| fid)
    }

    /// Stamp the constructor an allocation runs when lowering resolved none at
    /// the site: a class's only constructor, or its nearest ancestor's.
    ///
    /// Does nothing on any other expression, so the caller asks
    /// [`Self::allocation_ctor_type`] first and that enumeration, which has no
    /// wildcard, stays the one list of what an allocation is.
    pub fn settle_allocation_ctor(&mut self, ctor: FunctionId) {
        if let HirExprKind::StackAlloc(site)
        | HirExprKind::HeapAlloc(site)
        | HirExprKind::SharedAlloc(site) = &mut self.kind
        {
            site.set_ctor_fid(Some(ctor));
        } else if let HirExprKind::ArenaAlloc(site) = &mut self.kind {
            site.set_ctor_fid(Some(ctor));
        }
    }

    /// The unwind edge of a `new`-allocation of any tier, for the pass that
    /// stamps what the edge releases of the block; `None` for every other
    /// expression.
    ///
    /// Read through the same enumeration as [`Self::allocation_args_mut`].
    pub fn allocation_unwind_mut(&mut self) -> Option<&mut UnwindEdge> {
        self.as_allocation_mut().map(|site| site.unwind)
    }

    /// The value arguments a `new`-allocation hands to its constructor, across
    /// all four storage tiers. `None` for every other expression.
    ///
    /// Beside [`HirExpr::allocation_ctor_type`] rather than spelled at each
    /// caller, and for the same reason: a pass that resolves the constructor
    /// edge from one list of allocation variants and reads the arguments from
    /// another has two lists to keep in step, and a fifth tier added to only
    /// one of them resolves an edge whose arguments are then silently empty.
    pub fn allocation_args(&self) -> Option<&[HirExpr]> {
        self.as_allocation().map(|(_, _, args, _)| args)
    }

    /// Mutable counterpart of [`Self::allocation_args`], for a rewrite of the
    /// arguments a constructor receives.
    pub fn allocation_args_mut(&mut self) -> Option<&mut Vec<HirExpr>> {
        self.as_allocation_mut().map(|site| site.args)
    }

    /// The mutable parts of a `new`-allocation of any tier.
    ///
    /// Enumerated with **no wildcard**, like `Self::as_allocation` it must
    /// agree with: a fifth tier answers here or fails to compile.
    fn as_allocation_mut(&mut self) -> Option<AllocationSiteMut<'_>> {
        match &mut self.kind {
            HirExprKind::StackAlloc(a)
            | HirExprKind::HeapAlloc(a)
            | HirExprKind::SharedAlloc(a) => Some(AllocationSiteMut {
                args: &mut a.args,
                unwind: &mut a.unwind,
            }),
            HirExprKind::ArenaAlloc(a) => Some(AllocationSiteMut {
                args: &mut a.args,
                unwind: &mut a.unwind,
            }),
            HirExprKind::Prefetch(_)
            | HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => None,
        }
    }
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
    /// ([`HirExpr::alloc_tier`]), never this. A caller merely *describing* a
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
    use axle_diagnostics::Span;

    use super::*;
    use crate::expr::{HirAllocation, HirArenaAllocation};
    use crate::ids::{ArenaId, FunctionId};
    use crate::{HirAllocStrategy, HirNodeId, TypeId};

    fn dummy_alloc(kind_ctor: impl Fn(HirAllocation) -> HirExprKind) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 0),
            HirType::Unit,
            kind_ctor(HirAllocation {
                ctor: Default::default(),
                ty: TypeId::new(0),
                args: vec![],
                strategy: HirAllocStrategy::default(),
                unwind: Default::default(),
                escape: Default::default(),
                ctor_fid: None,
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

    /// Every allocation variant classifies through the shared `as_allocation`,
    /// so `alloc_tier` and `allocation_ctor_type` agree (both `Some`, same
    /// tier + ctor type). The exhaustive match (no wildcard) additionally
    /// forces a new allocation `HirExprKind` variant to break the build here —
    /// a missed variant would silently swallow a throwing constructor's
    /// exception in `may_throw`.
    #[test]
    fn test_alloc_tier_and_ctor_type_agree_on_every_alloc_variant() {
        for (ctor, tier) in [
            (
                HirExprKind::StackAlloc as fn(HirAllocation) -> HirExprKind,
                Tier::Stack,
            ),
            (HirExprKind::HeapAlloc, Tier::Heap),
            (HirExprKind::SharedAlloc, Tier::Shared),
        ] {
            let e = dummy_alloc(ctor);
            assert_eq!(e.alloc_tier(), Some(tier));
            assert_eq!(e.allocation_ctor_type(), Some(TypeId::new(0)));
        }
        // The Arena tier carries a distinct `HirArenaAllocation` payload.
        let arena = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 0),
            HirType::Unit,
            HirExprKind::ArenaAlloc(HirArenaAllocation {
                ty: TypeId::new(0),
                args: vec![],
                arena: ArenaId::new(0),
                strategy: HirAllocStrategy::default(),
                unwind: Default::default(),
                finalizer: None,
                ctor_fid: None,
                ctor: Default::default(),
            }),
        );
        assert_eq!(arena.alloc_tier(), Some(Tier::Arena));
        assert_eq!(arena.allocation_ctor_type(), Some(TypeId::new(0)));
    }

    /// Any value serves as the argument fixture; the test only needs to read it back
    /// as the same literal it was built from.
    const ARG_VALUE: i128 = 7;
    /// Two arguments, so that replacing the list and extending it are told apart.
    const ARG_COUNT: usize = 2;
    const CTOR: u32 = 5;

    fn int_arg() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 0),
            HirType::I32,
            HirExprKind::IntLiteral(ARG_VALUE),
        )
    }

    fn arena_alloc() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 0),
            HirType::Unit,
            HirExprKind::ArenaAlloc(HirArenaAllocation {
                ty: TypeId::new(0),
                args: vec![],
                arena: ArenaId::new(0),
                strategy: HirAllocStrategy::default(),
                unwind: Default::default(),
                finalizer: None,
                ctor_fid: None,
                ctor: Default::default(),
            }),
        )
    }

    fn every_allocation_tier() -> Vec<HirExpr> {
        vec![
            dummy_alloc(HirExprKind::StackAlloc),
            dummy_alloc(HirExprKind::HeapAlloc),
            dummy_alloc(HirExprKind::SharedAlloc),
            arena_alloc(),
        ]
    }

    #[test]
    fn test_allocation_ctor_fid_is_none_until_settled() {
        let mut alloc = dummy_alloc(HirExprKind::StackAlloc);
        assert_eq!(alloc.allocation_ctor_fid(), None);
        alloc.settle_allocation_ctor(FunctionId::new(CTOR));
        assert_eq!(alloc.allocation_ctor_fid(), Some(FunctionId::new(CTOR)));
    }

    /// A site on any tier runs a constructor, so settling must reach every tier, the
    /// arena one included.
    #[test]
    fn test_settle_allocation_ctor_stamps_every_allocation_tier() {
        for mut alloc in every_allocation_tier() {
            alloc.settle_allocation_ctor(FunctionId::new(CTOR));
            assert_eq!(alloc.allocation_ctor_fid(), Some(FunctionId::new(CTOR)));
        }
    }

    /// Only the two heap tiers owe their block back: a frame slot handed to
    /// `free` is an address that never came from the allocator, and a shared
    /// payload handed to it misses its header.
    #[test]
    fn test_abandoned_block_release_names_the_release_of_each_tier() {
        let cases = [
            (Tier::Heap, AbandonedBlockRelease::HeapFree),
            (Tier::Shared, AbandonedBlockRelease::SharedRelease),
            (Tier::Stack, AbandonedBlockRelease::Withheld),
            (Tier::Arena, AbandonedBlockRelease::Withheld),
        ];
        for (tier, release) in cases {
            assert_eq!(tier.abandoned_block_release(), release, "{tier:?}");
        }
    }

    /// Every allocation tier exposes its edge to the stamp, and nothing else does.
    #[test]
    fn test_allocation_unwind_mut_reaches_every_tier_and_nothing_else() {
        for mut alloc in every_allocation_tier() {
            let edge = alloc
                .allocation_unwind_mut()
                .expect("an allocation has an edge");
            edge.set_abandoned_block_release(AbandonedBlockRelease::HeapFree);
            assert_eq!(
                alloc.allocation_unwind_mut().map(|e| e.replay().abandoned),
                Some(AbandonedBlockRelease::HeapFree)
            );
        }
        assert!(int_arg().allocation_unwind_mut().is_none());
    }

    #[test]
    fn test_settle_allocation_ctor_leaves_a_non_allocation_unchanged() {
        let mut expr = int_arg();
        expr.settle_allocation_ctor(FunctionId::new(CTOR));
        assert!(matches!(expr.kind, HirExprKind::IntLiteral(ARG_VALUE)));
        assert_eq!(expr.allocation_ctor_fid(), None);
    }

    #[test]
    fn test_allocation_args_mut_extends_the_arguments_on_every_tier() {
        for mut alloc in every_allocation_tier() {
            let args = alloc
                .allocation_args_mut()
                .expect("an allocation exposes its arguments");
            args.push(int_arg());
            args.push(int_arg());
            assert_eq!(
                alloc.allocation_args().map(<[HirExpr]>::len),
                Some(ARG_COUNT)
            );
        }
    }

    #[test]
    fn test_allocation_args_is_empty_for_an_argless_allocation() {
        let alloc = dummy_alloc(HirExprKind::HeapAlloc);
        assert_eq!(
            alloc.allocation_args().map(<[HirExpr]>::is_empty),
            Some(true)
        );
    }

    #[test]
    fn test_allocation_args_and_ctor_type_are_none_for_a_non_allocation() {
        let mut expr = int_arg();
        assert!(expr.allocation_args().is_none());
        assert!(expr.allocation_args_mut().is_none());
        assert_eq!(expr.allocation_ctor_type(), None);
    }

    /// `Prefetch` wraps an allocation but addresses storage that already exists, so it
    /// must not take the inner allocation's tier, constructor or arguments.
    #[test]
    fn test_alloc_tier_prefetch_wrapping_an_allocation_is_not_an_allocation() {
        let prefetch = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 0),
            HirType::Unit,
            HirExprKind::Prefetch(Box::new(dummy_alloc(HirExprKind::HeapAlloc))),
        );
        assert_eq!(prefetch.alloc_tier(), None);
        assert_eq!(prefetch.allocation_ctor_type(), None);
        assert!(prefetch.allocation_args().is_none());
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
