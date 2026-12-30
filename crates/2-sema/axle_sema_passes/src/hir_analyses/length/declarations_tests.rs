//! Unit tests for the declaration walk the length analyses share.

use axle_common::lang::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

use super::declarations::for_each_declaration;

const OUTER_FIRST: LocalId = LocalId::new(1);
const NESTED: LocalId = LocalId::new(2);
const OUTER_LAST: LocalId = LocalId::new(3);

fn block(stmts: Vec<HirStmt>) -> HirBlock {
    HirBlock::new(stmts, Span::dummy())
}

fn decl(local: LocalId) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            name: String::from("v"),
            ty: HirType::I32,
            init: None,
            mutability: Mutability::Mutable,
        }),
        Span::dummy(),
    )
}

fn seen_in(body: &HirBlock) -> Vec<LocalId> {
    let mut seen = Vec::new();
    for_each_declaration(body, |declaration| seen.push(declaration.local));
    seen
}

/// A nested block's `let` is seen between its neighbours, in source order.
#[test]
fn test_for_each_declaration_nested_block_is_walked_in_source_order() {
    let body = block(vec![
        decl(OUTER_FIRST),
        HirStmt::new(HirStmtKind::Block(block(vec![decl(NESTED)])), Span::dummy()),
        decl(OUTER_LAST),
    ]);

    assert_eq!(seen_in(&body), vec![OUTER_FIRST, NESTED, OUTER_LAST]);
}

/// A body with no `let` hands the rule nothing.
#[test]
fn test_for_each_declaration_body_without_a_let_sees_nothing() {
    assert_eq!(seen_in(&block(Vec::new())), Vec::<LocalId>::new());
}
