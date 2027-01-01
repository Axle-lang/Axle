//! Tests for the re-read of a stored place: `HirExpr::store_read_back`,
//! `HirExpr::store_target_parts` and `HirAssignExpr::rebinds_a_name_of_its_target`.
//!
//! The question each one answers is whether spelling the target a second time
//! runs something again or lands on another storage, so the fixtures differ in
//! exactly that: the target's holder (a value struct, a class object, a call, an
//! array), and what the stored value does to the name the target goes through.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, TypeId};
use axle_hir_core::ops::CastKind;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::stamp::Stamped;
use axle_hir_core::ty::{ArraySize, HirType, ScalarSignedness};
use axle_hir_core::verdict::{AccessBytes, HirLenSource, IndexSignedness};

use super::*;
use crate::expr::{CallEffect, HirCallExpr, HirCallTarget, HirCastExpr};

const STORED: LocalId = LocalId::new(1);
const OTHER: LocalId = LocalId::new(2);
const PARAM: ParamId = ParamId::new(0);
const OWNER: TypeId = TypeId::new(3);
const ID_START: u32 = 100;
const ELEMENT_COUNT: u64 = 4;

fn expr(kind: HirExprKind, ty: HirType) -> HirExpr {
    HirExpr::new(HirNodeId::new(1), Span::dummy(), ty, kind)
}

fn local(id: LocalId, ty: HirType) -> HirExpr {
    expr(HirExprKind::Local(id), ty)
}

fn int(value: i128) -> HirExpr {
    expr(HirExprKind::IntLiteral(value), HirType::I32)
}

fn assign(target: HirLValue, value: HirExpr) -> HirExpr {
    expr(
        HirExprKind::Assign(HirAssignExpr {
            target,
            value: Box::new(value),
        }),
        HirType::I64,
    )
}

fn struct_ty() -> HirType {
    HirType::User(OWNER)
}

fn class_ty() -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(OWNER)))
}

fn dynamic_array_ty() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    }
}

fn static_array_ty() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(ELEMENT_COUNT),
    }
}

fn field_of(receiver: HirExpr) -> HirLValue {
    HirLValue::Field {
        receiver: Box::new(receiver),
        index: FieldIndex::new(0),
        origin: OWNER,
        bytes: AccessBytes::default(),
    }
}

fn index_of(receiver: HirExpr, idx: HirExpr) -> HirLValue {
    HirLValue::Index {
        receiver: Box::new(receiver),
        idx: Box::new(idx),
        idx_signedness: IndexSignedness::default(),
        check: Stamped::default(),
        len_source: HirLenSource::default(),
        bytes: AccessBytes::default(),
    }
}

fn call_returning(ty: HirType) -> HirExpr {
    expr(
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect: CallEffect::default(),
        }),
        ty,
    )
}

fn address_of(operand: HirExpr) -> HirExpr {
    expr(HirExprKind::AddrOf(Box::new(operand)), HirType::I64)
}

fn cast_over(inner: HirExpr) -> HirExpr {
    expr(
        HirExprKind::Cast(HirCastExpr {
            signedness: ScalarSignedness::default(),
            expr: Box::new(inner),
            to: HirType::I64,
            kind: CastKind::Upcast,
            narrowing_fit: Default::default(),
        }),
        HirType::I64,
    )
}

fn ids() -> NodeIdAllocator {
    NodeIdAllocator::new(ID_START)
}

/// The value `value` rebinds `STORED` with, as the store's right-hand side.
fn rebinding_stored() -> HirExpr {
    assign(HirLValue::Local(STORED), local(OTHER, class_ty()))
}

fn is_a_read_of_local(read: &HirExpr, id: LocalId) -> bool {
    matches!(read.kind, HirExprKind::Local(local) if local == id)
}

fn is_a_read_of_field_of_local(read: &HirExpr, id: LocalId) -> bool {
    let HirExprKind::Field(field) = &read.kind else {
        return false;
    };
    is_a_read_of_local(&field.receiver, id)
}

fn parts_count(store: &mut HirExpr) -> Option<usize> {
    store.store_target_parts().map(|parts| parts.len())
}

#[test]
fn test_store_read_back_of_a_local_store_reads_that_local() {
    let store = assign(HirLValue::Local(STORED), int(1));
    let read = store
        .store_read_back(&mut ids())
        .expect("a local store reads back");
    assert!(is_a_read_of_local(&read, STORED));
    assert_eq!(read.ty, HirType::I64);
    assert_eq!(read.span, store.span);
}

#[test]
fn test_store_read_back_of_a_param_store_reads_that_param() {
    let store = assign(HirLValue::Param(PARAM), int(1));
    let read = store
        .store_read_back(&mut ids())
        .expect("a param store reads back");
    assert!(matches!(read.kind, HirExprKind::Param(param) if param == PARAM));
}

#[test]
fn test_store_read_back_of_a_read_back_takes_a_fresh_node_id() {
    let store = assign(HirLValue::Local(STORED), int(1));
    let read = store
        .store_read_back(&mut ids())
        .expect("a local store reads back");
    assert_eq!(read.id, HirNodeId::new(ID_START));
}

#[test]
fn test_store_read_back_of_a_value_that_is_no_assignment_is_none() {
    assert!(int(1).store_read_back(&mut ids()).is_none());
    assert!(local(STORED, HirType::I32)
        .store_read_back(&mut ids())
        .is_none());
}

#[test]
fn test_store_read_back_of_a_store_through_a_pointer_is_none() {
    let pointer = local(STORED, HirType::Ptr(None));
    let store = assign(HirLValue::Deref(Box::new(pointer)), int(1));
    assert!(store.store_read_back(&mut ids()).is_none());
}

#[test]
fn test_store_read_back_of_a_field_of_a_struct_local_reads_the_field() {
    let store = assign(field_of(local(STORED, struct_ty())), int(1));
    let read = store
        .store_read_back(&mut ids())
        .expect("a field store reads back");
    assert!(is_a_read_of_field_of_local(&read, STORED));
}

#[test]
fn test_store_read_back_of_a_field_of_a_class_local_reads_the_field() {
    let store = assign(field_of(local(STORED, class_ty())), int(1));
    let read = store
        .store_read_back(&mut ids())
        .expect("a field store reads back");
    assert!(is_a_read_of_field_of_local(&read, STORED));
}

#[test]
fn test_store_read_back_of_a_field_of_a_call_is_none() {
    let store = assign(field_of(call_returning(class_ty())), int(1));
    assert!(store.store_read_back(&mut ids()).is_none());
}

/// A class object is reached through its name, so rebinding the name moves the
/// field to another object: the read would name the wrong field.
#[test]
fn test_store_read_back_of_a_class_field_whose_value_rebinds_the_object_is_none() {
    let value = cast_over(rebinding_stored());
    let store = assign(field_of(local(STORED, class_ty())), value);
    assert!(store.store_read_back(&mut ids()).is_none());
}

#[test]
fn test_store_read_back_of_a_class_field_whose_value_takes_the_object_address_is_none() {
    let value = address_of(local(STORED, class_ty()));
    let store = assign(field_of(local(STORED, class_ty())), value);
    assert!(store.store_read_back(&mut ids()).is_none());
}

/// A struct is stored in the slot of its name, so a rebinding writes the same
/// storage the field lives in.
#[test]
fn test_store_read_back_of_a_struct_field_whose_value_rebinds_the_struct_reads_the_field() {
    let store = assign(field_of(local(STORED, struct_ty())), rebinding_stored());
    let read = store
        .store_read_back(&mut ids())
        .expect("the slot is the same");
    assert!(is_a_read_of_field_of_local(&read, STORED));
}

#[test]
fn test_store_read_back_of_a_field_whose_value_rebinds_another_name_reads_the_field() {
    let value = assign(HirLValue::Local(OTHER), int(2));
    let store = assign(field_of(local(STORED, class_ty())), value);
    assert!(store.store_read_back(&mut ids()).is_some());
}

/// Storing through the name leaves the name's value intact, so the read is safe.
#[test]
fn test_store_read_back_of_a_class_field_whose_value_stores_through_the_name_reads_the_field() {
    let inner_store = assign(field_of(local(STORED, class_ty())), int(2));
    let store = assign(field_of(local(STORED, class_ty())), inner_store);
    assert!(store.store_read_back(&mut ids()).is_some());
}

/// A bare name rebound inside its own store: `x = (x = 2)` ends with
/// `x` holding the outer value, which is what a read-back gives.
#[test]
fn test_store_read_back_of_a_local_whose_value_rebinds_it_still_reads_it() {
    let store = assign(HirLValue::Local(STORED), rebinding_stored());
    let read = store
        .store_read_back(&mut ids())
        .expect("a local store reads back");
    assert!(is_a_read_of_local(&read, STORED));
}

#[test]
fn test_store_target_parts_of_a_local_store_is_none() {
    let mut store = assign(HirLValue::Local(STORED), int(1));
    assert_eq!(parts_count(&mut store), None);
}

#[test]
fn test_store_target_parts_of_a_field_of_a_struct_local_is_empty() {
    let mut store = assign(field_of(local(STORED, struct_ty())), int(1));
    assert_eq!(parts_count(&mut store), Some(0));
}

/// A struct returned by a call is a value nothing holds: its slot cannot be named.
#[test]
fn test_store_target_parts_of_a_field_of_a_struct_returned_by_a_call_is_none() {
    let mut store = assign(field_of(call_returning(struct_ty())), int(1));
    assert_eq!(parts_count(&mut store), None);
}

#[test]
fn test_store_target_parts_of_a_field_of_a_class_returned_by_a_call_keeps_the_call() {
    let mut store = assign(field_of(call_returning(class_ty())), int(1));
    assert_eq!(parts_count(&mut store), Some(1));
}

#[test]
fn test_store_target_parts_of_a_class_field_of_a_local_drops_the_plain_name() {
    let mut store = assign(field_of(local(STORED, class_ty())), int(1));
    assert_eq!(parts_count(&mut store), Some(0));
}

/// The name is rebound by the value, so a second spelling would land elsewhere:
/// the name must be held in a part of its own.
#[test]
fn test_store_target_parts_of_a_class_field_whose_value_rebinds_the_name_keeps_the_name() {
    let mut store = assign(field_of(local(STORED, class_ty())), rebinding_stored());
    assert_eq!(parts_count(&mut store), Some(1));
}

#[test]
fn test_store_target_parts_of_an_array_slot_at_a_literal_is_empty() {
    let mut store = assign(index_of(local(STORED, static_array_ty()), int(0)), int(1));
    assert_eq!(parts_count(&mut store), Some(0));
}

/// An index that runs a call is a part of its own, so the call runs once.
#[test]
fn test_store_target_parts_of_a_dynamic_array_slot_at_a_call_keeps_the_call() {
    let index = call_returning(HirType::I64);
    let mut store = assign(index_of(local(STORED, dynamic_array_ty()), index), int(1));
    assert_eq!(parts_count(&mut store), Some(1));
}

#[test]
fn test_store_target_parts_of_a_static_array_slot_at_a_call_keeps_the_call() {
    let index = call_returning(HirType::I64);
    let mut store = assign(index_of(local(STORED, static_array_ty()), index), int(1));
    assert_eq!(parts_count(&mut store), Some(1));
}

#[test]
fn test_store_target_parts_of_a_store_through_a_pointer_is_none() {
    let pointer = local(STORED, HirType::Ptr(None));
    let mut store = assign(HirLValue::Deref(Box::new(pointer)), int(1));
    assert_eq!(parts_count(&mut store), None);
}

#[test]
fn test_store_target_parts_of_a_value_that_is_no_assignment_is_none() {
    let mut value = int(1);
    assert!(value.store_target_parts().is_none());
}

fn store_of(target: HirLValue, value: HirExpr) -> HirAssignExpr {
    let HirExprKind::Assign(store) = assign(target, value).kind else {
        panic!("an assignment expected")
    };
    store
}

#[test]
fn test_rebinds_a_name_of_its_target_when_the_value_assigns_the_class_object() {
    let store = store_of(field_of(local(STORED, class_ty())), rebinding_stored());
    assert!(store.rebinds_a_name_of_its_target());
}

#[test]
fn test_rebinds_a_name_of_its_target_when_the_value_only_reads_another_name() {
    let value = local(OTHER, HirType::I32);
    let store = store_of(field_of(local(STORED, class_ty())), value);
    assert!(!store.rebinds_a_name_of_its_target());
}

#[test]
fn test_rebinds_a_name_of_its_target_for_a_plain_local_store_is_false() {
    let store = store_of(HirLValue::Local(STORED), int(1));
    assert!(!store.rebinds_a_name_of_its_target());
}

#[test]
fn test_rebinds_a_name_of_its_target_finds_a_rebinding_two_levels_down() {
    let nested = cast_over(cast_over(rebinding_stored()));
    let store = store_of(field_of(local(STORED, class_ty())), nested);
    assert!(store.rebinds_a_name_of_its_target());
}

#[test]
fn test_rebinds_a_name_of_its_target_finds_a_rebinding_in_a_call_argument() {
    let call = expr(
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![rebinding_stored()],
            callee_span: Span::dummy(),
            effect: CallEffect::default(),
        }),
        HirType::I64,
    );
    let store = store_of(field_of(local(STORED, class_ty())), call);
    assert!(store.rebinds_a_name_of_its_target());
}

/// A store through the name leaves the binding's value intact, so it is no rebinding.
#[test]
fn test_rebinds_a_name_of_its_target_ignores_a_store_through_the_name() {
    let inner = assign(field_of(local(STORED, class_ty())), int(2));
    let store = store_of(field_of(local(STORED, class_ty())), inner);
    assert!(!store.rebinds_a_name_of_its_target());
}

#[test]
fn test_rebinds_a_name_of_its_target_for_a_different_name_is_false() {
    let inner = assign(HirLValue::Local(OTHER), int(2));
    let store = store_of(field_of(local(STORED, class_ty())), inner);
    assert!(!store.rebinds_a_name_of_its_target());
}

/// The index is a bare name the value rebinds, so the slot moves under the store.
#[test]
fn test_rebinds_a_name_of_its_target_when_the_index_name_is_rebound_is_true() {
    let index = local(STORED, HirType::I64);
    let value = assign(HirLValue::Local(STORED), int(1));
    let store = store_of(index_of(local(OTHER, dynamic_array_ty()), index), value);
    assert!(store.rebinds_a_name_of_its_target());
}

/// With a literal index the slot is fixed, and the rebound name is no part of it.
#[test]
fn test_rebinds_a_name_of_its_target_when_only_an_unused_name_is_rebound_is_false() {
    let value = assign(HirLValue::Local(STORED), int(1));
    let store = store_of(index_of(local(OTHER, dynamic_array_ty()), int(0)), value);
    assert!(!store.rebinds_a_name_of_its_target());
}
