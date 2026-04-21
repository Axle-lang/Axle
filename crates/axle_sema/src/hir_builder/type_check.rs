//! HIR-based type-flow checks.
//!
//! Audit V4 §18 Phase G.6. Ports the remaining pass2_typecheck /
//! pass2_resolution diagnostics to HIR walkers so those passes can
//! retire cleanly:
//!
//! - **E0009 "Missing return value"**: bare `return;` inside a
//!   function whose declared return type is non-Unit. Ported from
//!   `pass2_typecheck::control_flow::check_return`.
//!
//! - **"missing a return statement" (E0001)**: a non-Unit function
//!   whose body doesn't terminate on every path. Mirrors
//!   `pass2_typecheck::function_body::check_function_body` +
//!   `terminators::block_has_return`.
//!
//! - **E0008 / E0013 "break/continue outside loop"**: a `break;` /
//!   `continue;` reached while no enclosing loop is active. Ported
//!   from `pass2_typecheck::mod::check_statement`.
//!
//! All three run from `build_with_ctx` after the HIR is constructed.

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
        // Loop-context check is independent of return-type flavor.
        check_break_continue_scopes(&f.body, 0, errors);
    }
}

// ── E0008 / E0013: break or continue outside a loop body ───────────────────

fn check_break_continue_scopes(
    block: &HirBlock,
    loop_depth: u32,
    errors: &mut Vec<SemanticError>,
) {
    for s in &block.stmts {
        check_stmt_break_continue(s, loop_depth, errors);
    }
}

fn check_stmt_break_continue(stmt: &HirStmt, loop_depth: u32, errors: &mut Vec<SemanticError>) {
    match &stmt.kind {
        HirStmtKind::Break if loop_depth == 0 => {
            errors.push(SemanticError::break_outside_loop(stmt.span));
        }
        HirStmtKind::Continue if loop_depth == 0 => {
            errors.push(SemanticError::continue_outside_loop(stmt.span));
        }
        HirStmtKind::While(w) => check_break_continue_scopes(&w.body, loop_depth + 1, errors),
        HirStmtKind::DoWhile(dw) => {
            check_break_continue_scopes(&dw.body, loop_depth + 1, errors)
        }
        HirStmtKind::ForLoop(fl) => {
            check_break_continue_scopes(&fl.body, loop_depth + 1, errors)
        }
        HirStmtKind::ForOf(fo) => {
            check_break_continue_scopes(&fo.body, loop_depth + 1, errors)
        }
        HirStmtKind::ForIn(fi) => {
            check_break_continue_scopes(&fi.body, loop_depth + 1, errors)
        }
        HirStmtKind::Block(b) => check_break_continue_scopes(b, loop_depth, errors),
        HirStmtKind::If(i) => {
            check_break_continue_scopes(&i.then_block, loop_depth, errors);
            if let Some(b) = &i.else_block {
                check_break_continue_scopes(b, loop_depth, errors);
            }
            if let Some(ei) = &i.else_if {
                check_stmt_break_continue(ei, loop_depth, errors);
            }
        }
        HirStmtKind::Switch(sw) => {
            // `break` inside a switch case targets the switch, not an
            // enclosing loop — treat the switch body as a loop-like
            // scope so a bare break there doesn't fire E0008.
            for c in &sw.cases {
                check_break_continue_scopes(&c.body, loop_depth + 1, errors);
            }
            if let Some(d) = &sw.default {
                check_break_continue_scopes(d, loop_depth + 1, errors);
            }
        }
        HirStmtKind::TryCatch(tc) => {
            check_break_continue_scopes(&tc.try_block, loop_depth, errors);
            for c in &tc.catches {
                check_break_continue_scopes(&c.body, loop_depth, errors);
            }
        }
        HirStmtKind::TryResources(tr) => {
            check_break_continue_scopes(&tr.body, loop_depth, errors)
        }
        HirStmtKind::Synchronized(s) => {
            check_break_continue_scopes(&s.body, loop_depth, errors)
        }
        HirStmtKind::Defer(inner) => check_stmt_break_continue(inner, loop_depth, errors),
        _ => {}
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
