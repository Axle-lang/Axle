//! The one answer to "does evaluating this expression deliver storage nothing
//! else names, which the binding it lands in solely owns?".
//!
//! Three readers ask it of an initialiser or of a stored value: the drop-flag
//! candidates, the bindings the frame owns until they leave, and the store that
//! re-arms a release after a `drop` or an `own` move. Each keeps its own extra
//! conditions (an escape verdict, a parked receiver, a recorded move-out); none
//! defines "fresh". Two definitions drift: one reader frees a value the other
//! leaves, and a shape one of them forgot answers "not fresh" without a trace.
//!
//! The classification is one match over every [`HirExprKind`] variant, so a new
//! kind has to be placed here before the workspace compiles. A kind that cannot
//! be proven fresh from its own node answers [`FreshStorage::NotFresh`] with the
//! reason named; the cost is a leak, never a double release.
//!
//! Entry: the bare node a declaration or a store carries, and the callee
//! verdicts. Exit: a [`FreshStorage`]; no wrapper is looked through, because the
//! readers file their release for the shape the declaration has.

use axle_hir::{HirAllocation, HirExpr, HirExprKind};

use crate::hir_analyses::alloc_routing::reclaimed_with_frame;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// What the evaluation of an expression delivers.
#[derive(Clone, Copy, Debug)]
pub(in super::super) enum FreshStorage<'e> {
    /// A new allocation made where the expression is written.
    Allocation { kind: AllocationKind<'e> },
    /// The result of a call whose callee provably hands it over.
    HandedOverCall,
    /// Storage that cannot be proven to be the binding's alone. The reason is
    /// the refusal as data: it names the shape a later widening would start
    /// from, and the tests hold each kind to its own.
    NotFresh {
        #[cfg_attr(not(test), allow(dead_code))]
        reason: NotFreshReason,
    },
}

/// The shape of a fresh allocation.
#[derive(Clone, Copy, Debug)]
pub(in super::super) enum AllocationKind<'e> {
    /// `new T(..)`: one heap object, carrying its construction facts.
    Object { alloc: &'e HirAllocation },
    /// A `new T[n]` outside the frame's reclaim.
    HeapArray,
    /// A `new T[n]` the frame gives back itself (a stack slot or an arena bump);
    /// a release would hand a frame address to the allocator.
    FrameReclaimedArray,
}

/// Why an expression is not known to deliver storage the binding solely owns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum NotFreshReason {
    /// The expression computes a scalar, a query or an effect: no storage.
    NoStorage,
    /// A read of storage that already existed: a name, a field, a slot.
    ExistingStorage,
    /// A cast, a block or a branch around a value: only a reader that looks
    /// through the wrapper can judge the value inside.
    Wrapper,
    /// A value with no header of its own (a struct or enum literal, a tuple):
    /// fresh only when every pointer inside it was obtained here.
    ValueAggregate,
    /// An array or string literal, repeat or concatenation: its tier is a
    /// per-site routing decision made after this pass, and a single release
    /// plan cannot be right for every tier.
    TierDecidedLater,
    /// Storage the frame reclaims by itself: a stack or arena object.
    FrameResident,
    /// Storage released through a count or an environment teardown, not by a
    /// scope-exit free.
    OtherReleasePlan,
    /// A call whose callee may return an alias of an argument or a field.
    CalleeMayAlias,
    /// A launch or an awaited result: fresh only when the launch is proven to
    /// hand its value over, which a node alone does not say.
    ResultOfLaunch,
}

impl<'e> FreshStorage<'e> {
    /// What `expr` delivers, given what callees hand over.
    pub(in super::super) fn of(expr: &'e HirExpr, results: CalleeReturns<'_>) -> Self {
        match &expr.kind {
            HirExprKind::HeapAlloc(alloc) => Self::Allocation {
                kind: AllocationKind::Object { alloc },
            },
            HirExprKind::NewArray(_) => match reclaimed_with_frame(expr) {
                true => Self::Allocation {
                    kind: AllocationKind::FrameReclaimedArray,
                },
                false => Self::Allocation {
                    kind: AllocationKind::HeapArray,
                },
            },
            HirExprKind::Call(call) => match results.hands_over(&call.target) {
                true => Self::HandedOverCall,
                false => Self::not_fresh(NotFreshReason::CalleeMayAlias),
            },
            HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::StringConcat { .. } => Self::not_fresh(NotFreshReason::TierDecidedLater),
            HirExprKind::StackAlloc(_) | HirExprKind::ArenaAlloc(_) => {
                Self::not_fresh(NotFreshReason::FrameResident)
            }
            HirExprKind::SharedAlloc(_)
            | HirExprKind::ShareOwned(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::Closure(_) => Self::not_fresh(NotFreshReason::OtherReleasePlan),
            HirExprKind::Await(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_) => Self::not_fresh(NotFreshReason::ResultOfLaunch),
            HirExprKind::StructInit(_)
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::TupleInit(_) => Self::not_fresh(NotFreshReason::ValueAggregate),
            HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Cast(_) => Self::not_fresh(NotFreshReason::Wrapper),
            HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::EnvCapture(_) => Self::not_fresh(NotFreshReason::ExistingStorage),
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::Unary(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => Self::not_fresh(NotFreshReason::NoStorage),
        }
    }

    fn not_fresh(reason: NotFreshReason) -> Self {
        Self::NotFresh { reason }
    }

    /// `true` when a scope-exit release of the binding frees this storage: an
    /// object, a heap array or a handed-over call result.
    pub(in super::super) fn is_released_by_the_binding(&self) -> bool {
        match self {
            Self::Allocation { kind } => match kind {
                AllocationKind::Object { .. } | AllocationKind::HeapArray => true,
                AllocationKind::FrameReclaimedArray => false,
            },
            Self::HandedOverCall => true,
            Self::NotFresh { .. } => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        ArrayCountCheck, CallEffect, DataInit, FrameConfinement, FunctionId, HirAllocStrategy,
        HirAllocation, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirNewArray, HirNodeId,
        HirType, LocalId, TypeId,
    };
    use axle_hir_facts::ownership::retention::OwnershipFacts;

    use super::{AllocationKind, FreshStorage, NotFreshReason};
    use crate::hir_passes::memory::drop_insertion::program::callee_returns::{
        CalleeReturns, TraitDispatch,
    };
    use crate::hir_passes::memory::drop_insertion::program::returns_fresh::ReturnedStorage;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn array(confinement: FrameConfinement) -> HirExpr {
        let mut buffer = HirNewArray {
            elem: HirType::I64,
            count: Box::new(expr(HirExprKind::Local(LocalId::new(0)))),
            strategy: HirAllocStrategy::LibcMalloc,
            runtime_check: ArrayCountCheck::RequireNonNegative,
            data_init: DataInit::default(),
            supersedes: None,
            confinement: FrameConfinement::default(),
        };
        buffer.set_confinement(confinement);
        let owned = HirType::HeapOwned(Box::new(HirType::I64));
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            owned,
            HirExprKind::NewArray(buffer),
        )
    }

    fn object() -> HirExpr {
        expr(HirExprKind::HeapAlloc(HirAllocation {
            escape: Default::default(),
            ctor: Default::default(),
            ctor_fid: None,
            ty: TypeId::new(1),
            args: Vec::new(),
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
        }))
    }

    fn call() -> HirExpr {
        expr(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect: CallEffect::default(),
        }))
    }

    /// The classification of `node` when the one function it may call is proven
    /// to return `verdict`.
    fn classify(node: &HirExpr, verdict: ReturnedStorage) -> FreshStorage<'_> {
        let facts = OwnershipFacts::from_tables(Vec::new(), Vec::new());
        let dispatch = TraitDispatch::default();
        let results = CalleeReturns {
            facts: &facts,
            proven: &[verdict],
            dispatch: &dispatch,
        };
        FreshStorage::of(node, results)
    }

    fn reason_of(node: &HirExpr) -> Option<NotFreshReason> {
        match classify(node, ReturnedStorage::Unproven) {
            FreshStorage::NotFresh { reason } => Some(reason),
            FreshStorage::Allocation { .. } | FreshStorage::HandedOverCall => None,
        }
    }

    #[test]
    fn test_fresh_storage_an_object_allocation_is_released_by_the_binding() {
        let node = object();
        let fresh = classify(&node, ReturnedStorage::Unproven);
        assert!(matches!(
            fresh,
            FreshStorage::Allocation {
                kind: AllocationKind::Object { .. }
            }
        ));
        assert!(fresh.is_released_by_the_binding());
    }

    #[test]
    fn test_fresh_storage_a_heap_array_is_released_by_the_binding() {
        let node = array(FrameConfinement::default());
        let fresh = classify(&node, ReturnedStorage::Unproven);
        assert!(matches!(
            fresh,
            FreshStorage::Allocation {
                kind: AllocationKind::HeapArray
            }
        ));
        assert!(fresh.is_released_by_the_binding());
    }

    #[test]
    fn test_fresh_storage_a_frame_reclaimed_array_is_not_released_by_the_binding() {
        let node = array(FrameConfinement::Confined);
        let fresh = classify(&node, ReturnedStorage::Unproven);
        assert!(matches!(
            fresh,
            FreshStorage::Allocation {
                kind: AllocationKind::FrameReclaimedArray
            }
        ));
        assert!(!fresh.is_released_by_the_binding());
    }

    #[test]
    fn test_fresh_storage_a_handing_over_call_is_released_by_the_binding() {
        let node = call();
        for verdict in [ReturnedStorage::SoleOwner, ReturnedStorage::FreshAlloc] {
            let fresh = classify(&node, verdict);
            assert!(matches!(fresh, FreshStorage::HandedOverCall));
            assert!(fresh.is_released_by_the_binding());
        }
    }

    #[test]
    fn test_fresh_storage_a_call_that_may_alias_is_not_fresh() {
        let node = call();
        let fresh = classify(&node, ReturnedStorage::Unproven);
        assert!(!fresh.is_released_by_the_binding());
        assert_eq!(reason_of(&node), Some(NotFreshReason::CalleeMayAlias));
    }

    #[test]
    fn test_fresh_storage_a_read_or_a_scalar_names_its_reason() {
        let read = expr(HirExprKind::Local(LocalId::new(0)));
        assert_eq!(reason_of(&read), Some(NotFreshReason::ExistingStorage));
        let scalar = expr(HirExprKind::IntLiteral(1));
        assert_eq!(reason_of(&scalar), Some(NotFreshReason::NoStorage));
    }

    #[test]
    fn test_fresh_storage_an_array_literal_waits_for_its_tier() {
        let literal = expr(HirExprKind::ArrayInit(Vec::new()));
        assert_eq!(reason_of(&literal), Some(NotFreshReason::TierDecidedLater));
    }
}
