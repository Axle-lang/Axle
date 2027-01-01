//! Tests for `HirExpr::is_an_array_literal_block`: a block that allocates the buffer
//! an array literal is, at a dynamic array type. A static array, a name from outside
//! and a bare literal are not that block.

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ty::{ArraySize, HirType};

use crate::expr::{HirExpr, HirExprKind};
use crate::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

const BUFFER: LocalId = LocalId::new(1);
const OUTER: LocalId = LocalId::new(9);
const ELEMENTS: usize = 4;

fn expr(kind: HirExprKind, ty: HirType) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
}

fn dynamic_array() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    }
}

fn static_array() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(ELEMENTS as u64),
    }
}

/// `{ let buffer = <init>; buffer }`, typed `ty`.
fn block_binding(init: HirExpr, ty: HirType) -> HirExpr {
    let declared = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: BUFFER,
            name: "buffer".to_string(),
            ty: dynamic_array(),
            init: Some(init),
            mutability: Mutability::Immutable,
        }),
        Span::dummy(),
    );
    let result = expr(HirExprKind::Local(BUFFER), dynamic_array());
    let block = HirBlock::with_result(vec![declared], result, Span::dummy());
    expr(HirExprKind::Block(Box::new(block)), ty)
}

fn fresh_buffer() -> HirExpr {
    expr(HirExprKind::ArrayInit(Vec::new()), dynamic_array())
}

#[test]
fn test_is_an_array_literal_block_a_fresh_dynamic_buffer_is_a_literal() {
    assert!(block_binding(fresh_buffer(), dynamic_array()).is_an_array_literal_block());
}

#[test]
fn test_is_an_array_literal_block_a_nullable_dynamic_buffer_is_a_literal() {
    let nullable = HirType::Nullable(Box::new(dynamic_array()));
    assert!(block_binding(fresh_buffer(), nullable).is_an_array_literal_block());
}

/// A static array is laid out in its holder: it has no buffer for the block to allocate.
#[test]
fn test_is_an_array_literal_block_a_static_array_is_not_a_literal() {
    assert!(!block_binding(fresh_buffer(), static_array()).is_an_array_literal_block());
}

/// A block whose buffer is another name's does not allocate the literal's buffer.
#[test]
fn test_is_an_array_literal_block_a_buffer_from_outside_is_not_a_literal() {
    let outer = expr(HirExprKind::Local(OUTER), dynamic_array());
    assert!(!block_binding(outer, dynamic_array()).is_an_array_literal_block());
}

#[test]
fn test_is_an_array_literal_block_a_bare_array_literal_is_not_a_block() {
    assert!(!fresh_buffer().is_an_array_literal_block());
}

#[test]
fn test_is_an_array_literal_block_a_block_of_a_plain_value_is_not_a_literal() {
    let value = expr(HirExprKind::IntLiteral(1), HirType::I32);
    let block = HirBlock::with_result(Vec::new(), value, Span::dummy());
    let plain = expr(HirExprKind::Block(Box::new(block)), dynamic_array());
    assert!(!plain.is_an_array_literal_block());
}
