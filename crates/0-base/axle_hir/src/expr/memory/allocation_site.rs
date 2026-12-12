//! The `new`-allocation an expression is: its storage tier, the constructor it
//! runs, its arguments and its unwind edge.
//!
//! Every reader that asks whether an expression allocates, and what, goes
//! through the one classifier here. It is enumerated with no wildcard, so the
//! tier view and the constructor view cannot drift apart.

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::ty::Tier;

use crate::expr::{HirExpr, HirExprKind, UnwindEdge};

/// The parts of a `new`-allocation a pass rewrites in place, borrowed from
/// whichever payload the tier's variant carries.
struct AllocationSiteMut<'a> {
    args: &'a mut Vec<HirExpr>,
    unwind: &'a mut UnwindEdge,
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
    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn settle_allocation_ctor(&mut self, ctor: FunctionId) {
        match &mut self.kind {
            HirExprKind::StackAlloc(site)
            | HirExprKind::HeapAlloc(site)
            | HirExprKind::SharedAlloc(site) => site.set_ctor_fid(Some(ctor)),
            HirExprKind::ArenaAlloc(site) => site.set_ctor_fid(Some(ctor)),
            _ => {}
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

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{ArenaId, FunctionId, HirNodeId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{AbandonedBlockRelease, HirAllocStrategy};

    use super::*;
    use crate::expr::{HirAllocation, HirArenaAllocation};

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
}
