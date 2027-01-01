//! Tests for `HirStmt::whole_value` and `HirStmt::as_returned_value`: the one value a
//! statement hands on, as a declaration's initialiser, an expression, or a `return`.

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ty::HirType;

use crate::expr::{HirExpr, HirExprKind};
use crate::stmt::{HirStmt, HirStmtKind, HirThrowStmt, HirVariableDecl};

const DECLARED: LocalId = LocalId::new(1);
const VALUE: i128 = 4;

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
}

fn value() -> HirExpr {
    expr(HirExprKind::IntLiteral(VALUE))
}

fn stmt(kind: HirStmtKind) -> HirStmt {
    HirStmt::new(kind, Span::dummy())
}

fn declaration(init: Option<HirExpr>) -> HirStmt {
    stmt(HirStmtKind::VariableDecl(HirVariableDecl {
        local: DECLARED,
        name: "declared".to_string(),
        ty: HirType::I32,
        init,
        mutability: Mutability::Mutable,
    }))
}

fn is_the_value(found: Option<&HirExpr>) -> bool {
    matches!(found, Some(expr) if matches!(expr.kind, HirExprKind::IntLiteral(VALUE)))
}

#[test]
fn test_whole_value_a_declaration_gives_its_initialiser() {
    assert!(is_the_value(declaration(Some(value())).whole_value()));
}

/// A declaration with no initialiser hands on nothing: the name is filled later.
#[test]
fn test_whole_value_a_declaration_without_an_initialiser_is_none() {
    assert!(declaration(None).whole_value().is_none());
}

#[test]
fn test_whole_value_an_expression_statement_gives_the_expression() {
    assert!(is_the_value(
        stmt(HirStmtKind::Expression(value())).whole_value()
    ));
}

#[test]
fn test_whole_value_a_return_gives_the_returned_value() {
    assert!(is_the_value(
        stmt(HirStmtKind::Return(Some(value()))).whole_value()
    ));
}

#[test]
fn test_whole_value_a_bare_return_is_none() {
    assert!(stmt(HirStmtKind::Return(None)).whole_value().is_none());
}

/// A throw carries an exception, not the value the enclosing function hands on.
#[test]
fn test_whole_value_a_throw_is_none() {
    let thrown = stmt(HirStmtKind::Throw(HirThrowStmt {
        value: value(),
        thrown_class: None,
        value_owned: false,
        withheld: Vec::new(),
    }));
    assert!(thrown.whole_value().is_none());
}

#[test]
fn test_as_returned_value_a_return_gives_its_value() {
    assert!(is_the_value(
        stmt(HirStmtKind::Return(Some(value()))).as_returned_value()
    ));
}

#[test]
fn test_as_returned_value_a_bare_return_is_none() {
    assert!(stmt(HirStmtKind::Return(None))
        .as_returned_value()
        .is_none());
}

/// An expression statement's value is not returned: only a `return` returns.
#[test]
fn test_as_returned_value_an_expression_statement_is_none() {
    assert!(stmt(HirStmtKind::Expression(value()))
        .as_returned_value()
        .is_none());
}

#[test]
fn test_as_returned_value_a_declaration_with_an_initialiser_is_none() {
    assert!(declaration(Some(value())).as_returned_value().is_none());
}
