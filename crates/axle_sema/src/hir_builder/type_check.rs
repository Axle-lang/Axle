//! HIR-based type-flow checks.
//!
//! Audit V4 §18 Phase G.6.1. Ports two diagnostics from the legacy
//! `analyzer::pass2_typecheck` onto HIR walkers so that pass retires
//! cleanly:
//!
//! - **E0009 "Missing return value"**: a bare `return;` inside a
//!   function whose declared return type is non-Unit. Produced from
//!   `pass2_typecheck::control_flow::check_return` originally.
//!
//! - **"missing a return statement" (E0001)**: a function whose
//!   declared return type is non-Unit but whose body does not
//!   exhaustively terminate via `return` / `throw` on every path.
//!   Mirrors `pass2_typecheck::function_body::check_function_body`
//!   + `pass2_typecheck::terminators::block_has_return`.
//!
//! Both run from `build_with_ctx` after the HIR is constructed.

use crate::error::{ErrorCode, SemanticError};
use axle_hir::{HirBlock, HirProgram, HirStmt, HirStmtKind, HirType};

pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for f in &program.functions {
        if f.is_native {
            continue;
        }
        if is_non_unit(&f.return_type) {
            check_returns_carry_value(&f.body, errors);
            if !block_terminates(&f.body) {
                errors.push(SemanticError::new(
                    ErrorCode::E0001,
                    format!(
                        "Function '{}' with return type '{:?}' is missing a return statement",
                        f.name, f.return_type
                    ),
                    f.span,
                ));
            }
        } else {
            check_returns_carry_value(&f.body, errors);
        }
    }
}

fn is_non_unit(ty: &HirType) -> bool {
    !matches!(ty, HirType::Unit)
}

// ── E0009: bare return with non-void fn ────────────────────────────────────

fn check_returns_carry_value(block: &HirBlock, errors: &mut Vec<SemanticError>) {
    for s in &block.stmts {
        check_stmt_for_bare_return(s, errors);
    }
}

fn check_stmt_for_bare_return(stmt: &HirStmt, errors: &mut Vec<SemanticError>) {
    match &stmt.kind {
        HirStmtKind::Return(None) => {
            errors.push(SemanticError::new(
                ErrorCode::E0009,
                "Missing return value",
                stmt.span,
            ));
        }
        HirStmtKind::Return(Some(_)) => {}
        HirStmtKind::Block(b) => check_returns_carry_value(b, errors),
        HirStmtKind::If(i) => {
            check_returns_carry_value(&i.then_block, errors);
            if let Some(b) = &i.else_block {
                check_returns_carry_value(b, errors);
            }
            if let Some(ei) = &i.else_if {
                check_stmt_for_bare_return(ei, errors);
            }
        }
        HirStmtKind::While(w) => check_returns_carry_value(&w.body, errors),
        HirStmtKind::DoWhile(dw) => check_returns_carry_value(&dw.body, errors),
        HirStmtKind::ForLoop(fl) => check_returns_carry_value(&fl.body, errors),
        HirStmtKind::ForOf(fo) => check_returns_carry_value(&fo.body, errors),
        HirStmtKind::ForIn(fi) => check_returns_carry_value(&fi.body, errors),
        HirStmtKind::Switch(sw) => {
            for case in &sw.cases {
                check_returns_carry_value(&case.body, errors);
            }
            if let Some(d) = &sw.default {
                check_returns_carry_value(d, errors);
            }
        }
        HirStmtKind::TryCatch(tc) => {
            check_returns_carry_value(&tc.try_block, errors);
            for c in &tc.catches {
                check_returns_carry_value(&c.body, errors);
            }
        }
        HirStmtKind::TryResources(tr) => check_returns_carry_value(&tr.body, errors),
        HirStmtKind::Synchronized(s) => check_returns_carry_value(&s.body, errors),
        HirStmtKind::Defer(inner) => check_stmt_for_bare_return(inner, errors),
        _ => {}
    }
}

// ── Missing-return-statement: does every path exit via return/throw? ───────

fn block_terminates(block: &HirBlock) -> bool {
    let stmts = &block.stmts;
    if stmts.is_empty() {
        return block.result.is_some();
    }
    // Any return / throw anywhere guarantees at least one path exits.
    // (Mirrors the legacy `block_has_return` first-pass check.)
    if stmts.iter().any(|s| {
        matches!(
            s.kind,
            HirStmtKind::Return(_) | HirStmtKind::Throw(_)
        )
    }) {
        return true;
    }
    // Otherwise, inspect the last statement for structural termination.
    let last = stmts.last().expect("non-empty");
    stmt_terminates(last) || block.result.is_some()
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
        // Tail expression = implicit return (Axle semantics). The
        // hir_builder currently only sets `HirBlock.result` for lambda
        // expression-bodies; regular function bodies keep their tail
        // as the last `HirStmtKind::Expression` inside `stmts`.
        // Mirror legacy `terminators.rs::block_has_return`.
        HirStmtKind::Expression(_) => true,
        _ => false,
    }
}
