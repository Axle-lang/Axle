//! **E0001 missing return statement** — every path through a non-Unit
//! function must end on a `return`, `throw`, or tail expression.
//!
//! `block_terminates` / `stmt_terminates` walk the HIR structurally:
//! a block terminates if it contains a `return` / `throw` anywhere, or
//! if its last statement structurally terminates (recursively for
//! blocks / `if`-chains), or if it carries a tail-expression.

use crate::error::SemanticError;
use crate::pretty::pretty_type;
use axle_hir::{HirBlock, HirFunction, HirStmt, HirStmtKind, HirTypeDef, TypeId};

/// Emit `E0001 missing return statement` if the function body
/// doesn't terminate on every path.
pub fn check_function(
    f: &HirFunction,
    types: &[(TypeId, HirTypeDef)],
    errors: &mut Vec<SemanticError>,
) {
    if !block_terminates(&f.body) {
        errors.push(SemanticError::missing_return(
            &f.name,
            &pretty_type(types, &f.return_type),
            f.span,
        ));
    }
}

fn block_terminates(block: &HirBlock) -> bool {
    let stmts = &block.stmts;
    if stmts.is_empty() {
        return block.result.is_some();
    }
    // Any return / throw anywhere guarantees at least one path exits.
    if stmts
        .iter()
        .any(|s| matches!(s.kind, HirStmtKind::Return(_) | HirStmtKind::Throw(_)))
    {
        return true;
    }
    // Otherwise, inspect the last statement for structural termination.
    // The early return at the top guards `stmts.is_empty()`, so the
    // `if let Some` is just a defensive shape — no expect() needed (F-29).
    if let Some(last) = stmts.last() {
        stmt_terminates(last) || block.result.is_some()
    } else {
        block.result.is_some()
    }
}

fn stmt_terminates(stmt: &HirStmt) -> bool {
    match &stmt.kind {
        HirStmtKind::Return(_) | HirStmtKind::Throw(_) => true,
        HirStmtKind::Block(b) => block_terminates(b),
        HirStmtKind::If(i) => {
            let then_ok = block_terminates(&i.then_block);
            let else_ok = if let Some(b) = &i.else_block {
                block_terminates(b)
            } else if let Some(ei) = &i.else_if {
                stmt_terminates(ei)
            } else {
                false
            };
            then_ok && else_ok
        }
        // Tail expression = implicit return (Axle semantics).
        HirStmtKind::Expression(_) => true,
        _ => false,
    }
}
