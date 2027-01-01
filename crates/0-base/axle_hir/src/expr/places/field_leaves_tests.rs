//! Tests for `HirExpr::aggregate_literal_parts` and `HirExpr::literal_contents`: the
//! values a literal holds, where a struct, a tuple or an enum payload is read by field
//! and an array by element. An array is not an aggregate, so the two answers differ.

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
use axle_hir_core::positions::{FieldIndex, VariantIndex};
use axle_hir_core::ty::HirType;

use crate::expr::{HirExpr, HirExprKind, HirFieldInit, HirStructInit};

const OWNER: TypeId = TypeId::new(1);
const FIRST: i128 = 1;
const SECOND: i128 = 2;

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
}

fn int(value: i128) -> HirExpr {
    expr(HirExprKind::IntLiteral(value))
}

fn struct_of(values: Vec<HirExpr>) -> HirExpr {
    let fields = values
        .into_iter()
        .enumerate()
        .map(|(position, value)| HirFieldInit {
            index: FieldIndex::at(position),
            value,
            span: Span::dummy(),
        })
        .collect();
    expr(HirExprKind::StructInit(HirStructInit {
        ty: OWNER,
        fields,
        name_span: Span::dummy(),
    }))
}

fn enum_with(payload: Vec<HirExpr>) -> HirExpr {
    expr(HirExprKind::EnumCtor {
        enum_ty: OWNER,
        variant_index: VariantIndex::new(0),
        discriminant: 0,
        payload,
    })
}

fn count(parts: Option<Vec<&HirExpr>>) -> Option<usize> {
    parts.map(|values| values.len())
}

#[test]
fn test_aggregate_literal_parts_a_struct_gives_each_field_value() {
    let literal = struct_of(vec![int(FIRST), int(SECOND)]);
    assert_eq!(count(literal.aggregate_literal_parts()), Some(2));
}

#[test]
fn test_aggregate_literal_parts_a_tuple_gives_each_element() {
    let literal = expr(HirExprKind::TupleInit(vec![int(FIRST), int(SECOND)]));
    assert_eq!(count(literal.aggregate_literal_parts()), Some(2));
}

#[test]
fn test_aggregate_literal_parts_an_enum_gives_its_payload() {
    let literal = enum_with(vec![int(FIRST)]);
    assert_eq!(count(literal.aggregate_literal_parts()), Some(1));
}

/// An array is not read by field, so it has no aggregate parts.
#[test]
fn test_aggregate_literal_parts_an_array_literal_has_none() {
    let literal = expr(HirExprKind::ArrayInit(vec![int(FIRST), int(SECOND)]));
    assert_eq!(count(literal.aggregate_literal_parts()), None);
}

#[test]
fn test_aggregate_literal_parts_a_read_of_a_local_has_none() {
    let read = expr(HirExprKind::Local(LocalId::new(1)));
    assert_eq!(count(read.aggregate_literal_parts()), None);
}

#[test]
fn test_literal_contents_an_array_gives_each_element() {
    let literal = expr(HirExprKind::ArrayInit(vec![
        int(FIRST),
        int(SECOND),
        int(FIRST),
    ]));
    assert_eq!(count(literal.literal_contents()), Some(3));
}

#[test]
fn test_literal_contents_an_empty_array_gives_no_element() {
    let literal = expr(HirExprKind::ArrayInit(Vec::new()));
    assert_eq!(count(literal.literal_contents()), Some(0));
}

/// Anything `aggregate_literal_parts` reads is a literal's contents too.
#[test]
fn test_literal_contents_a_struct_gives_its_field_values() {
    let literal = struct_of(vec![int(FIRST), int(SECOND)]);
    assert_eq!(count(literal.literal_contents()), Some(2));
}

#[test]
fn test_literal_contents_a_plain_integer_has_none() {
    assert_eq!(count(int(FIRST).literal_contents()), None);
}

/// A literal inside a literal is one of its contents, not the contents of that one.
#[test]
fn test_literal_contents_a_nested_struct_is_one_content_of_the_array() {
    let inner = struct_of(vec![int(FIRST), int(SECOND)]);
    let literal = expr(HirExprKind::ArrayInit(vec![inner]));
    let contents = literal.literal_contents().expect("an array has contents");
    assert_eq!(contents.len(), 1);
    assert!(matches!(contents[0].kind, HirExprKind::StructInit(_)));
}
