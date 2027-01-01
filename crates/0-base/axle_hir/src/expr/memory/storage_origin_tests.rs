//! Tests for `StorageOrigin::is_a_new_value`: the origins that build a value where it
//! is written. A read, a branch or a launch builds nothing there.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
use axle_hir_core::positions::{FieldIndex, VariantIndex};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::SpawnRuntime;

use crate::expr::{
    CallEffect, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFieldInit, HirSpawn,
    HirStructInit,
};
use crate::stmt::HirBlock;

const CALLEE: FunctionId = FunctionId::new(3);
const OWNER: TypeId = TypeId::new(1);
const ELEMENT: i128 = 5;

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
}

fn call() -> HirExpr {
    expr(HirExprKind::Call(HirCallExpr {
        target: HirCallTarget::Function(CALLEE),
        args: Vec::new(),
        callee_span: Span::dummy(),
        effect: CallEffect::default(),
    }))
}

fn int(value: i128) -> HirExpr {
    expr(HirExprKind::IntLiteral(value))
}

fn is_a_new_value(value: &HirExpr) -> bool {
    value.storage_origin().is_a_new_value()
}

#[test]
fn test_is_a_new_value_a_call_builds_its_result_where_it_is_written() {
    assert!(is_a_new_value(&call()));
}

#[test]
fn test_is_a_new_value_a_struct_literal_is_new() {
    let literal = expr(HirExprKind::StructInit(HirStructInit {
        ty: OWNER,
        fields: vec![HirFieldInit {
            index: FieldIndex::new(0),
            value: int(ELEMENT),
            span: Span::dummy(),
        }],
        name_span: Span::dummy(),
    }));
    assert!(is_a_new_value(&literal));
}

#[test]
fn test_is_a_new_value_an_enum_literal_is_new() {
    let literal = expr(HirExprKind::EnumCtor {
        enum_ty: OWNER,
        variant_index: VariantIndex::new(0),
        discriminant: 0,
        payload: vec![int(ELEMENT)],
    });
    assert!(is_a_new_value(&literal));
}

#[test]
fn test_is_a_new_value_a_tuple_literal_is_new() {
    assert!(is_a_new_value(&expr(HirExprKind::TupleInit(vec![int(
        ELEMENT
    )]))));
}

#[test]
fn test_is_a_new_value_an_array_literal_is_new() {
    assert!(is_a_new_value(&expr(HirExprKind::ArrayInit(vec![int(
        ELEMENT
    )]))));
}

/// A name is read where it stands: the storage it names was built elsewhere.
#[test]
fn test_is_a_new_value_a_local_read_is_not_new() {
    assert!(!is_a_new_value(&expr(HirExprKind::Local(LocalId::new(1)))));
}

#[test]
fn test_is_a_new_value_an_integer_is_not_new() {
    assert!(!is_a_new_value(&int(ELEMENT)));
}

/// A block's value is the value of its result, which is not built by the block.
#[test]
fn test_is_a_new_value_a_block_is_not_new() {
    let block = HirBlock::with_result(Vec::new(), int(ELEMENT), Span::dummy());
    assert!(!is_a_new_value(&expr(HirExprKind::Block(Box::new(block)))));
}

/// A launch hands out a handle to work that runs elsewhere; nothing is built here.
#[test]
fn test_is_a_new_value_a_launch_is_not_new() {
    let spawned = expr(HirExprKind::Spawn(HirSpawn::launch(
        Box::new(call()),
        SpawnRuntime::Task,
    )));
    assert!(!is_a_new_value(&spawned));
}
