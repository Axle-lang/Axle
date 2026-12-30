//! Which values the exit release of a name frees, one origin at a time and
//! through the branches of a choice.

use axle_common::DataInit;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
use axle_hir_core::positions::{FieldIndex, VariantIndex};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{
    ArrayCountCheck, ArrayCountProof, FrameConfinement, HirAllocStrategy,
};

use axle_hir::expr::{
    CallEffect, HirAllocation, HirCallExpr, HirCallTarget, HirConditional, HirExpr, HirExprKind,
    HirFieldInit, HirNewArray, HirStructInit,
};

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::ReleaseByName;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::{
    CalleeReturns, TraitDispatch,
};
use crate::hir_passes::memory::drop_insertion::program::returns_fresh::ReturnedStorage;

const OBJECT_CLASS: TypeId = TypeId::new(1);

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
}

fn owned_object() -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(OBJECT_CLASS)))
}

fn array(confinement: FrameConfinement) -> HirExpr {
    let mut buffer = HirNewArray {
        elem: HirType::I64,
        count: Box::new(read()),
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
    let allocation = HirAllocation {
        escape: Default::default(),
        ctor: Default::default(),
        ctor_fid: None,
        ty: OBJECT_CLASS,
        args: Vec::new(),
        strategy: HirAllocStrategy::default(),
        unwind: Default::default(),
    };
    HirExpr {
        ty: owned_object(),
        ..expr(HirExprKind::HeapAlloc(allocation))
    }
}

fn call() -> HirExpr {
    let call = HirCallExpr {
        target: HirCallTarget::Function(FunctionId::new(0)),
        args: Vec::new(),
        callee_span: Span::dummy(),
        effect: CallEffect::default(),
    };
    HirExpr {
        ty: owned_object(),
        ..expr(HirExprKind::Call(call))
    }
}

fn read() -> HirExpr {
    expr(HirExprKind::Local(LocalId::new(0)))
}

fn null() -> HirExpr {
    expr(HirExprKind::NullLiteral)
}

fn number() -> HirExpr {
    expr(HirExprKind::IntLiteral(1))
}

fn enum_value(payload: Vec<HirExpr>) -> HirExpr {
    expr(HirExprKind::EnumCtor {
        enum_ty: TypeId::new(2),
        variant_index: VariantIndex::new(0),
        discriminant: 0,
        payload,
    })
}

fn struct_value(fields: Vec<HirExpr>) -> HirExpr {
    let fields = FieldIndex::numbered(&fields)
        .map(|(index, value)| HirFieldInit {
            index,
            value: value.clone(),
            span: Span::dummy(),
        })
        .collect();
    expr(HirExprKind::StructInit(HirStructInit {
        ty: TypeId::new(3),
        name_span: Span::dummy(),
        fields,
    }))
}

fn choice(when_true: HirExpr, when_false: HirExpr) -> HirExpr {
    expr(HirExprKind::Ternary(HirConditional {
        cond: Box::new(expr(HirExprKind::BoolLiteral(true))),
        then_expr: Box::new(when_true),
        else_expr: Box::new(when_false),
    }))
}

/// What the release of a name given `value` does, when the one function `value`
/// may call is proven to return `verdict`.
fn release(value: &HirExpr, verdict: ReturnedStorage) -> ReleaseByName {
    let facts = OwnershipFacts::from_tables(Vec::new(), Vec::new());
    let results = CalleeReturns {
        facts: &facts,
        proven: &[verdict],
        dispatch: &TraitDispatch::default(),
    };
    results.release_by_name(value)
}

/// The same, over a callee nothing is proven of.
fn release_of(value: &HirExpr) -> ReleaseByName {
    release(value, ReturnedStorage::Unproven)
}

#[test]
fn test_release_by_name_serves_an_object_and_a_heap_array() {
    assert_eq!(release_of(&object()), ReleaseByName::Serves);
    let heap_array = array(FrameConfinement::default());
    assert_eq!(release_of(&heap_array), ReleaseByName::Serves);
}

/// Owned by the name, but the bytes are the frame's.
#[test]
fn test_release_by_name_leaves_a_frame_array_to_the_frame() {
    let frame_array = array(FrameConfinement::Confined);
    assert_eq!(release_of(&frame_array), ReleaseByName::ServesNothing);
}

#[test]
fn test_release_by_name_serves_a_call_only_when_it_hands_its_result_over() {
    for proven in [ReturnedStorage::SoleOwner, ReturnedStorage::FreshAlloc] {
        assert_eq!(release(&call(), proven), ReleaseByName::Serves);
    }
    assert_eq!(release_of(&call()), ReleaseByName::ServesNothing);
}

#[test]
fn test_release_by_name_serves_no_read_no_number_and_no_literal_buffer() {
    let literal = expr(HirExprKind::ArrayInit(Vec::new()));
    for value in [read(), number(), null(), literal] {
        assert_eq!(release_of(&value), ReleaseByName::ServesNothing);
    }
}

#[test]
fn test_release_by_name_serves_an_enum_that_owns_its_payload() {
    let owning = enum_value(vec![object(), number()]);
    assert_eq!(release_of(&owning), ReleaseByName::Serves);
    let nested = enum_value(vec![call(), object()]);
    assert_eq!(
        release(&nested, ReturnedStorage::SoleOwner),
        ReleaseByName::Serves
    );
}

/// One borrowed part refuses the whole, and a number leaves nothing to free.
#[test]
fn test_release_by_name_refuses_an_enum_that_borrows_or_owns_nothing() {
    let borrowing = enum_value(vec![object(), call()]);
    assert_eq!(release_of(&borrowing), ReleaseByName::ServesNothing);
    let plain = enum_value(vec![number()]);
    assert_eq!(release_of(&plain), ReleaseByName::ServesNothing);
}

#[test]
fn test_release_by_name_serves_a_choice_whose_every_branch_it_serves() {
    let owned = [
        choice(object(), call()),
        choice(null(), call()),
        choice(object(), choice(null(), call())),
    ];
    for value in &owned {
        assert_eq!(
            release(value, ReturnedStorage::SoleOwner),
            ReleaseByName::Serves
        );
    }
}

#[test]
fn test_release_by_name_of_a_split_choice_waits_for_the_branch_that_ran() {
    let split = [
        choice(object(), read()),
        choice(read(), choice(null(), call())),
        choice(object(), array(FrameConfinement::Confined)),
    ];
    for value in &split {
        assert_eq!(
            release(value, ReturnedStorage::SoleOwner),
            ReleaseByName::ServesSomeBranches
        );
    }
}

#[test]
fn test_release_by_name_serves_no_choice_between_borrowed_values() {
    assert_eq!(
        release_of(&choice(read(), null())),
        ReleaseByName::ServesNothing
    );
    assert_eq!(
        release_of(&choice(null(), null())),
        ReleaseByName::ServesNothing
    );
}

/// The destructor of a struct releases every field, so one the literal only carries for
/// its owner keeps the whole value out.
#[test]
fn test_release_by_name_serves_a_struct_that_took_every_field_over() {
    let served = |fields: Vec<HirExpr>| release_of(&struct_value(fields));

    assert_eq!(served(vec![object(), number()]), ReleaseByName::Serves);
    let borrowed = HirExpr {
        ty: owned_object(),
        ..read()
    };
    let mixed = served(vec![object(), borrowed]);
    assert_eq!(mixed, ReleaseByName::ServesNothing);
}
