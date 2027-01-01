//! Tests for `HirExpr::kept_operands`: the values a literal keeps in the storage it
//! builds, one level down. A literal nested in a literal is one operand, not its fields.

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
use axle_hir_core::positions::{FieldIndex, VariantIndex};
use axle_hir_core::ty::HirType;

use crate::expr::{HirExpr, HirExprKind, HirFieldInit, HirStructInit};
use crate::stmt::HirBlock;

const FIRST: i128 = 1;
const SECOND: i128 = 2;
const THIRD: i128 = 3;
const STRUCT: TypeId = TypeId::new(1);
const ENUM: TypeId = TypeId::new(2);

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
        ty: STRUCT,
        fields,
        name_span: Span::dummy(),
    }))
}

fn enum_with(payload: Vec<HirExpr>) -> HirExpr {
    expr(HirExprKind::EnumCtor {
        enum_ty: ENUM,
        variant_index: VariantIndex::new(0),
        discriminant: 0,
        payload,
    })
}

fn is_int(operand: &HirExpr, value: i128) -> bool {
    matches!(operand.kind, HirExprKind::IntLiteral(found) if found == value)
}

#[test]
fn test_kept_operands_a_struct_literal_keeps_each_field_value_in_order() {
    let literal = struct_of(vec![int(FIRST), int(SECOND)]);
    let kept = literal.kept_operands();
    assert_eq!(kept.len(), 2);
    assert!(is_int(kept[0], FIRST));
    assert!(is_int(kept[1], SECOND));
}

#[test]
fn test_kept_operands_an_enum_constructor_keeps_its_payload() {
    let value = enum_with(vec![int(FIRST)]);
    let kept = value.kept_operands();
    assert_eq!(kept.len(), 1);
    assert!(is_int(kept[0], FIRST));
}

#[test]
fn test_kept_operands_an_enum_constructor_without_payload_keeps_nothing() {
    assert!(enum_with(Vec::new()).kept_operands().is_empty());
}

#[test]
fn test_kept_operands_an_array_literal_keeps_its_elements_in_order() {
    let value = expr(HirExprKind::ArrayInit(vec![
        int(FIRST),
        int(SECOND),
        int(THIRD),
    ]));
    let kept = value.kept_operands();
    assert_eq!(kept.len(), 3);
    assert!(is_int(kept[2], THIRD));
}

#[test]
fn test_kept_operands_an_empty_array_literal_keeps_nothing() {
    let value = expr(HirExprKind::ArrayInit(Vec::new()));
    assert!(value.kept_operands().is_empty());
}

#[test]
fn test_kept_operands_a_tuple_keeps_each_element() {
    let value = expr(HirExprKind::TupleInit(vec![int(FIRST), int(SECOND)]));
    assert_eq!(value.kept_operands().len(), 2);
}

/// A literal inside an array is kept whole: its own fields belong to it.
#[test]
fn test_kept_operands_a_literal_nested_in_an_array_is_one_operand() {
    let inner = struct_of(vec![int(FIRST), int(SECOND)]);
    let value = expr(HirExprKind::ArrayInit(vec![inner]));
    let kept = value.kept_operands();
    assert_eq!(kept.len(), 1);
    assert!(matches!(kept[0].kind, HirExprKind::StructInit(_)));
}

#[test]
fn test_kept_operands_a_struct_field_holding_an_enum_keeps_the_enum_whole() {
    let value = struct_of(vec![enum_with(vec![int(FIRST), int(SECOND)])]);
    let kept = value.kept_operands();
    assert_eq!(kept.len(), 1);
    assert!(matches!(kept[0].kind, HirExprKind::EnumCtor { .. }));
}

/// A block stores nothing into the storage it is a value of: its result is read,
/// not kept.
#[test]
fn test_kept_operands_a_block_keeps_nothing() {
    let block = HirBlock::with_result(Vec::new(), int(FIRST), Span::dummy());
    let value = expr(HirExprKind::Block(Box::new(block)));
    assert!(value.kept_operands().is_empty());
}

#[test]
fn test_kept_operands_a_read_of_a_local_keeps_nothing() {
    let value = expr(HirExprKind::Local(LocalId::new(1)));
    assert!(value.kept_operands().is_empty());
}
