//! Tests for `HirExpr::value_leaves_through_carriers`: the leaves a value can be,
//! reached through its branches and through a block whose tail only carries a value
//! its own `let` gave it.

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ty::HirType;

use crate::expr::{HirConditional, HirExpr, HirExprKind};
use crate::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

const FIRST: LocalId = LocalId::new(1);
const SECOND: LocalId = LocalId::new(2);
const THIRD: LocalId = LocalId::new(3);
const SEVEN: i128 = 7;

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
}

fn local(id: LocalId) -> HirExpr {
    expr(HirExprKind::Local(id))
}

fn ternary(then_expr: HirExpr, else_expr: HirExpr) -> HirExpr {
    let choice = HirConditional {
        cond: Box::new(expr(HirExprKind::BoolLiteral(true))),
        then_expr: Box::new(then_expr),
        else_expr: Box::new(else_expr),
    };
    expr(HirExprKind::Ternary(choice))
}

fn block(stmts: Vec<HirStmt>, result: HirExpr) -> HirExpr {
    let block = HirBlock::with_result(stmts, result, Span::dummy());
    expr(HirExprKind::Block(Box::new(block)))
}

/// `let <local> = 7;`
fn declared_seven(id: LocalId) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: id,
            name: "named".to_string(),
            ty: HirType::I32,
            init: Some(expr(HirExprKind::IntLiteral(SEVEN))),
            mutability: Mutability::Immutable,
        }),
        Span::dummy(),
    )
}

/// An expression statement that reads `local`.
fn reads(id: LocalId) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(local(id)), Span::dummy())
}

fn is_the_local(leaf: &HirExpr, id: LocalId) -> bool {
    matches!(leaf.kind, HirExprKind::Local(found) if found == id)
}

#[test]
fn test_value_leaves_through_carriers_a_plain_local_is_its_own_leaf() {
    let value = local(FIRST);
    let leaves = value.value_leaves_through_carriers();
    assert_eq!(leaves.len(), 1);
    assert!(is_the_local(leaves[0], FIRST));
}

#[test]
fn test_value_leaves_through_carriers_a_choice_gives_both_branches() {
    let value = ternary(local(FIRST), local(SECOND));
    let leaves = value.value_leaves_through_carriers();
    assert_eq!(leaves.len(), 2);
    assert!(is_the_local(leaves[0], FIRST));
    assert!(is_the_local(leaves[1], SECOND));
}

/// A choice inside a choice contributes its own leaves, not itself.
#[test]
fn test_value_leaves_through_carriers_a_choice_inside_a_choice_gives_every_leaf() {
    let inner = ternary(local(FIRST), local(SECOND));
    let value = ternary(inner, local(THIRD));
    let leaves = value.value_leaves_through_carriers();
    assert_eq!(leaves.len(), 3);
    assert!(is_the_local(leaves[2], THIRD));
}

/// A block whose tail is a choice has no `let` to carry through, so the branches
/// are the leaves.
#[test]
fn test_value_leaves_through_carriers_a_block_over_a_choice_gives_the_branches() {
    let value = block(Vec::new(), ternary(local(FIRST), local(SECOND)));
    let leaves = value.value_leaves_through_carriers();
    assert_eq!(leaves.len(), 2);
    assert!(is_the_local(leaves[1], SECOND));
}

/// `{ let x = 7; x }` carries the initialiser: the literal is the leaf, not the name.
#[test]
fn test_value_leaves_through_carriers_a_tail_that_only_carries_its_let_gives_the_initialiser() {
    let value = block(vec![declared_seven(FIRST)], local(FIRST));
    let leaves = value.value_leaves_through_carriers();
    assert_eq!(leaves.len(), 1);
    assert!(matches!(leaves[0].kind, HirExprKind::IntLiteral(SEVEN)));
}

/// A statement that reads the name before the tail keeps the name as the leaf.
#[test]
fn test_value_leaves_through_carriers_a_name_read_again_before_the_tail_stays_the_leaf() {
    let value = block(vec![declared_seven(FIRST), reads(FIRST)], local(FIRST));
    let leaves = value.value_leaves_through_carriers();
    assert_eq!(leaves.len(), 1);
    assert!(is_the_local(leaves[0], FIRST));
}

/// A tail that reads a name bound outside the block is no carried initialiser.
#[test]
fn test_value_leaves_through_carriers_a_name_from_outside_stays_the_leaf() {
    let value = block(vec![declared_seven(FIRST)], local(SECOND));
    let leaves = value.value_leaves_through_carriers();
    assert_eq!(leaves.len(), 1);
    assert!(is_the_local(leaves[0], SECOND));
}
