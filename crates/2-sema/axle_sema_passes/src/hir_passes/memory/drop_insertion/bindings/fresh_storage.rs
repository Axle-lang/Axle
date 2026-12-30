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
//! The classification is one match over every [`StorageOrigin`] variant, so a new
//! kind has to be placed here before the workspace compiles. A kind that cannot
//! be proven fresh from its own node answers [`FreshStorage::NotFresh`] with the
//! reason named; the cost is a leak, never a double release.
//!
//! Entry: the bare node a declaration or a store carries, and the callee
//! verdicts. Exit: a [`FreshStorage`]. A cast is looked through, since it changes
//! the type and not the storage; a block is not, since what it releases runs
//! before its value is received.

use axle_hir::expr::{HirAllocation, HirExpr, HirExprKind, StorageOrigin};

use axle_sema_facts::ownership::provenance::Premises;

use crate::hir_analyses::alloc_routing::reclaimed_with_frame;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// What the evaluation of an expression delivers.
#[derive(Clone, Copy, Debug)]
pub(in crate::hir_passes::memory) enum FreshStorage<'e> {
    /// A new allocation made where the expression is written.
    Allocation { kind: AllocationKind<'e> },
    /// The result of a call whose callee provably hands it over.
    HandedOverCall,
    /// An enum value whose payload was all obtained here.
    OwnedPayload,
    /// A choice every branch of which is one of the above, or yields `null`.
    OwnedChoice,
    /// A choice one branch of which is, and another is not: only the branch
    /// that ran says whether the binding releases it.
    PartlyOwnedChoice,
    /// Storage that cannot be proven to be the binding's alone. The reason is
    /// the refusal as data: a reader that knows how a kind is released without
    /// this proof decides from it.
    NotFresh { reason: NotFreshReason },
}

/// The shape of a fresh allocation.
#[derive(Clone, Copy, Debug)]
pub(in crate::hir_passes::memory) enum AllocationKind<'e> {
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
pub(in crate::hir_passes::memory) enum NotFreshReason {
    /// The expression computes a scalar, a query or an effect: no storage.
    NoStorage,
    /// A read of storage that already existed: a name, a field, a slot.
    ExistingStorage,
    /// A block, or a choice no branch of which is fresh: only a reader that
    /// looks through the wrapper can judge the value inside.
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
    /// What `expr` delivers, given what callees hand over. Read through the
    /// casts around it: `make()` received as a `T | null` is the same storage.
    pub(in crate::hir_passes::memory) fn of(expr: &'e HirExpr, results: CalleeReturns<'_>) -> Self {
        let expr = expr.peel_casts();
        match expr.storage_origin() {
            StorageOrigin::Object(alloc) => Self::Allocation {
                kind: AllocationKind::Object { alloc },
            },
            StorageOrigin::ZeroedBuffer => match reclaimed_with_frame(expr) {
                true => Self::Allocation {
                    kind: AllocationKind::FrameReclaimedArray,
                },
                false => Self::Allocation {
                    kind: AllocationKind::HeapArray,
                },
            },
            StorageOrigin::Call(call) => match results.hands_over(&call.target) {
                true => Self::HandedOverCall,
                false => Self::not_fresh(NotFreshReason::CalleeMayAlias),
            },
            StorageOrigin::ArrayLiteral(_)
            | StorageOrigin::ArrayRepeat
            | StorageOrigin::ArrayConcat
            | StorageOrigin::StringConcat => Self::not_fresh(NotFreshReason::TierDecidedLater),
            StorageOrigin::FrameObject => Self::not_fresh(NotFreshReason::FrameResident),
            StorageOrigin::SharedObject
            | StorageOrigin::ShareOfOwned
            | StorageOrigin::Environment => Self::not_fresh(NotFreshReason::OtherReleasePlan),
            StorageOrigin::Awaited | StorageOrigin::Launch => {
                Self::not_fresh(NotFreshReason::ResultOfLaunch)
            }
            StorageOrigin::EnumLiteral(payload) => {
                match Self::all_obtained_here(payload, results) {
                    true => Self::OwnedPayload,
                    false => Self::not_fresh(NotFreshReason::ValueAggregate),
                }
            }
            StorageOrigin::StructLiteral(_) | StorageOrigin::TupleLiteral => {
                Self::not_fresh(NotFreshReason::ValueAggregate)
            }
            StorageOrigin::Branch => Self::of_choice(expr, results),
            StorageOrigin::Block(_) | StorageOrigin::Cast => {
                Self::not_fresh(NotFreshReason::Wrapper)
            }
            StorageOrigin::LocalRead(_)
            | StorageOrigin::ParamRead(_)
            | StorageOrigin::Projection
            | StorageOrigin::Unshared
            | StorageOrigin::WeakShare
            | StorageOrigin::OtherRead => Self::not_fresh(NotFreshReason::ExistingStorage),
            StorageOrigin::Null | StorageOrigin::StringLiteral | StorageOrigin::NoStorage => {
                Self::not_fresh(NotFreshReason::NoStorage)
            }
        }
    }

    /// What a choice delivers, over the branches that yield a value.
    fn of_choice(choice: &HirExpr, results: CalleeReturns<'_>) -> Self {
        let mut some_owned = false;
        let mut some_foreign = false;
        for branch in choice.value_leaves_through_casts() {
            let holds_nothing =
                branch.leaves_join() || matches!(branch.kind, HirExprKind::NullLiteral);
            if holds_nothing {
                continue;
            }
            match FreshStorage::of(branch, results).is_released_by_the_binding() {
                true => some_owned = true,
                false => some_foreign = true,
            }
        }
        match (some_owned, some_foreign) {
            (true, false) => Self::OwnedChoice,
            (true, true) => Self::PartlyOwnedChoice,
            (false, _) => Self::not_fresh(NotFreshReason::Wrapper),
        }
    }

    /// `true` when `payload` holds some storage, all of it obtained here: the
    /// value that carries it is then the only one to name it.
    fn all_obtained_here(payload: &[HirExpr], results: CalleeReturns<'_>) -> bool {
        let mut owns_some = false;
        let all_here = payload.iter().all(|part| {
            let delivered = FreshStorage::of(part, results);
            owns_some |= delivered.is_released_by_the_binding();
            delivered.is_released_by_the_binding() || part.ty.is_primitive_or_void()
        });
        all_here && owns_some
    }

    fn not_fresh(reason: NotFreshReason) -> Self {
        Self::NotFresh { reason }
    }

    /// `true` when this may be storage that already had an owner: a read of it,
    /// or a call that may answer with an alias.
    pub(in crate::hir_passes::memory) fn already_had_an_owner(&self) -> bool {
        match self {
            Self::NotFresh { reason } => match reason {
                NotFreshReason::ExistingStorage | NotFreshReason::CalleeMayAlias => true,
                NotFreshReason::NoStorage
                | NotFreshReason::Wrapper
                | NotFreshReason::ValueAggregate
                | NotFreshReason::TierDecidedLater
                | NotFreshReason::FrameResident
                | NotFreshReason::OtherReleasePlan
                | NotFreshReason::ResultOfLaunch => false,
            },
            Self::PartlyOwnedChoice => true,
            Self::Allocation { .. }
            | Self::HandedOverCall
            | Self::OwnedPayload
            | Self::OwnedChoice => false,
        }
    }

    /// `true` when a scope-exit release of the binding frees this storage: an
    /// object, a heap array or a handed-over call result.
    pub(in super::super) fn is_released_by_the_binding(&self) -> bool {
        match self {
            Self::Allocation { kind } => match kind {
                AllocationKind::Object { .. } | AllocationKind::HeapArray => true,
                AllocationKind::FrameReclaimedArray => false,
            },
            Self::HandedOverCall | Self::OwnedPayload | Self::OwnedChoice => true,
            Self::PartlyOwnedChoice | Self::NotFresh { .. } => false,
        }
    }

    /// `true` when the branch that runs decides whether the binding releases
    /// this storage (`bindings::partly_owned_choice`).
    pub(in super::super) fn is_partly_owned(&self) -> bool {
        matches!(self, Self::PartlyOwnedChoice)
    }
}

impl CalleeReturns<'_> {
    /// `true` when the binding given `value` becomes its one owner: `value` is
    /// made here, handed over by the call that yields it, or a choice between
    /// such values.
    pub(in crate::hir_passes::memory) fn makes_a_sole_owner(&self, value: &HirExpr) -> bool {
        self.provenance_of(value).owes_a_release()
            || FreshStorage::of(value, *self).is_released_by_the_binding()
    }
}

#[cfg(test)]
mod tests {
    use axle_common::DataInit;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
    use axle_hir_core::positions::VariantIndex;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{
        ArrayCountCheck, ArrayCountProof, FrameConfinement, HirAllocStrategy,
    };

    use axle_hir::expr::{
        CallEffect, HirAllocation, HirCallExpr, HirCallTarget, HirConditional, HirExpr,
        HirExprKind, HirNewArray,
    };

    use axle_sema_facts::ownership::retention::OwnershipFacts;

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
            strategy: HirAllocStrategy::LibcUnzeroed,
            count_proof: Box::new(ArrayCountProof {
                check: ArrayCountCheck::RequireNonNegative,
                ..Default::default()
            }),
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
            FreshStorage::Allocation { .. }
            | FreshStorage::HandedOverCall
            | FreshStorage::OwnedPayload
            | FreshStorage::OwnedChoice
            | FreshStorage::PartlyOwnedChoice => None,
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

    fn enum_value(payload: Vec<HirExpr>) -> HirExpr {
        expr(HirExprKind::EnumCtor {
            enum_ty: TypeId::new(2),
            variant_index: VariantIndex::new(0),
            discriminant: 0,
            payload,
        })
    }

    #[test]
    fn test_fresh_storage_an_enum_owns_a_payload_made_in_place() {
        let node = enum_value(vec![object(), expr(HirExprKind::IntLiteral(1))]);
        let fresh = classify(&node, ReturnedStorage::Unproven);
        assert!(matches!(fresh, FreshStorage::OwnedPayload));
        assert!(fresh.is_released_by_the_binding());
        assert!(!fresh.already_had_an_owner());
    }

    #[test]
    fn test_fresh_storage_an_enum_over_a_scalar_owns_nothing() {
        let node = enum_value(vec![expr(HirExprKind::IntLiteral(1))]);
        assert_eq!(reason_of(&node), Some(NotFreshReason::ValueAggregate));
    }

    #[test]
    fn test_fresh_storage_an_enum_over_a_call_that_may_alias_is_not_fresh() {
        let mut alias = call();
        alias.ty = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))));
        let node = enum_value(vec![object(), alias]);
        assert_eq!(reason_of(&node), Some(NotFreshReason::ValueAggregate));
    }

    #[test]
    fn test_fresh_storage_only_a_read_or_an_aliasing_call_already_had_an_owner() {
        let had_an_owner = |node: &HirExpr, verdict| classify(node, verdict).already_had_an_owner();
        let read = expr(HirExprKind::Local(LocalId::new(0)));
        assert!(had_an_owner(&read, ReturnedStorage::Unproven));
        assert!(had_an_owner(&call(), ReturnedStorage::Unproven));
        assert!(!had_an_owner(&call(), ReturnedStorage::SoleOwner));
        assert!(!had_an_owner(&object(), ReturnedStorage::Unproven));
        let null = expr(HirExprKind::NullLiteral);
        assert!(!had_an_owner(&null, ReturnedStorage::Unproven));
    }

    fn choice(when_true: HirExpr, when_false: HirExpr) -> HirExpr {
        expr(HirExprKind::Ternary(HirConditional {
            cond: Box::new(expr(HirExprKind::BoolLiteral(true))),
            then_expr: Box::new(when_true),
            else_expr: Box::new(when_false),
        }))
    }

    #[test]
    fn test_fresh_storage_a_choice_is_owned_when_every_branch_is() {
        let null = || expr(HirExprKind::NullLiteral);
        let read = || expr(HirExprKind::Local(LocalId::new(0)));
        let owned = [
            choice(object(), call()),
            choice(null(), call()),
            choice(object(), choice(null(), call())),
        ];
        for node in &owned {
            assert!(classify(node, ReturnedStorage::SoleOwner).is_released_by_the_binding());
        }
        let partly = [
            choice(object(), read()),
            choice(read(), choice(null(), call())),
        ];
        for node in &partly {
            let fresh = classify(node, ReturnedStorage::SoleOwner);
            assert!(fresh.is_partly_owned() && fresh.already_had_an_owner());
            assert!(!fresh.is_released_by_the_binding());
        }
        let aliasing_call = call();
        assert!(!classify(&aliasing_call, ReturnedStorage::Unproven).is_partly_owned());
        assert_eq!(
            reason_of(&choice(read(), null())),
            Some(NotFreshReason::Wrapper)
        );
    }
}
