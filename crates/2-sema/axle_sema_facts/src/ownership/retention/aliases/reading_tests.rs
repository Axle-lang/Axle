//! [`OwnershipFacts::container_kept_by`] and [`OwnershipFacts::names_an_object`]
//! over hand-built reads: a projection of a number, of an object, of a buffer,
//! and of a field read through another field.

use axle_diagnostics::Span;
use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr, HirIndexExpr};
use axle_hir::program::HirProgram;
use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;

use crate::ownership::retention::OwnershipFacts;

const CLASS: TypeId = TypeId::new(1);
const ROOT: u32 = 5;
const BUFFER: u32 = 6;

fn facts() -> OwnershipFacts {
    OwnershipFacts::build(&HirProgram::new())
}

fn expr(id: u32, ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(id), Span::dummy(), ty, kind)
}

fn object() -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(CLASS)))
}

fn local(id: u32, ty: HirType) -> HirExpr {
    expr(id, ty, HirExprKind::Local(LocalId::new(id)))
}

fn field_of(receiver: HirExpr, ty: HirType) -> HirExpr {
    let field = HirFieldExpr::new(Box::new(receiver), FieldIndex::at(0), CLASS);
    expr(9, ty, HirExprKind::Field(field))
}

fn index_of(receiver: HirExpr, ty: HirType) -> HirExpr {
    let index = HirIndexExpr {
        receiver: Box::new(receiver),
        idx: Box::new(expr(8, HirType::I64, HirExprKind::IntLiteral(0))),
        idx_signedness: Default::default(),
        check: Default::default(),
        len_source: Default::default(),
        bytes: Default::default(),
    };
    expr(7, ty, HirExprKind::Index(index))
}

/// Whether `container` is the bare local `id`.
fn is_local(container: Option<&HirExpr>, id: u32) -> bool {
    matches!(container.map(|e| &e.kind), Some(HirExprKind::Local(local)) if *local == LocalId::new(id))
}

#[test]
fn test_container_kept_by_a_number_read_out_of_a_field_has_no_container() {
    let read = field_of(local(ROOT, object()), HirType::I64);
    assert!(facts().container_kept_by(&read).is_none());
}

#[test]
fn test_container_kept_by_an_object_read_out_of_a_field_is_its_receiver() {
    let read = field_of(local(ROOT, object()), object());
    assert!(is_local(facts().container_kept_by(&read), ROOT));
}

#[test]
fn test_container_kept_by_a_safe_field_read_is_its_receiver() {
    let field = HirFieldExpr::new(Box::new(local(ROOT, object())), FieldIndex::at(0), CLASS);
    let read = expr(9, object(), HirExprKind::SafeField(field));
    assert!(is_local(facts().container_kept_by(&read), ROOT));
}

#[test]
fn test_container_kept_by_an_element_read_is_the_indexed_array() {
    let read = index_of(local(BUFFER, object()), object());
    assert!(is_local(facts().container_kept_by(&read), BUFFER));
}

#[test]
fn test_container_kept_by_a_nested_projection_is_the_immediate_receiver_only() {
    let middle = field_of(local(ROOT, object()), object());
    let read = field_of(middle, object());
    let container = facts().container_kept_by(&read).map(|e| e.kind.clone());
    assert!(
        matches!(container, Some(HirExprKind::Field(_))),
        "the nearest container is the middle field, got {container:?}"
    );
}

#[test]
fn test_container_kept_by_a_bare_local_or_a_call_has_no_container() {
    assert!(facts().container_kept_by(&local(ROOT, object())).is_none());
    let literal = expr(3, object(), HirExprKind::IntLiteral(1));
    assert!(facts().container_kept_by(&literal).is_none());
}

#[test]
fn test_names_an_object_an_owned_object_and_a_nullable_one_name_storage() {
    assert!(facts().names_an_object(&object()));
    assert!(facts().names_an_object(&HirType::Nullable(Box::new(object()))));
}

#[test]
fn test_names_an_object_a_number_a_string_and_a_counted_handle_do_not() {
    let shared = HirType::HeapShared(Box::new(HirType::User(CLASS)));
    let cases = [
        HirType::I64,
        HirType::String,
        shared.clone(),
        HirType::Nullable(Box::new(shared)),
    ];
    for ty in cases {
        assert!(!facts().names_an_object(&ty), "{ty:?}");
    }
}

#[test]
fn test_names_an_object_a_class_the_facts_hold_no_record_of_names_storage() {
    assert!(facts().names_an_object(&HirType::User(CLASS)));
}
