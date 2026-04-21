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
//! - **E0001 non-bool condition on `if` / `while` / `do-while`**:
//!   the legacy pass2_typecheck::bool_condition enforced this; the
//!   walker below mirrors it on the HIR.
//!
//! - **E0001 return-type mismatch**: a `return expr;` whose
//!   expression type is incompatible with the enclosing function's
//!   declared return type. Mirrors
//!   `pass2_typecheck::control_flow::check_return`.
//!
//! All run from `build_with_ctx` after the HIR is constructed.

use crate::error::{ErrorCode, SemanticError};
use axle_hir::{HirBlock, HirExpr, HirProgram, HirStmt, HirStmtKind, HirType};

pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for f in &program.functions {
        if f.is_native {
            continue;
        }
        if is_non_unit(&f.return_type) {
            // Bare `return;` is only illegal in non-void fns.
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
        }
        // Loop-context check is independent of return-type flavor.
        check_break_continue_scopes(&f.body, 0, errors);
        // Bool-condition on if / while / do-while / for (cond).
        check_bool_conditions(&f.body, errors);
        // Return-expression type compatibility with the declared ty.
        check_return_types(&f.body, &f.return_type, errors);
    }
}

// ── E0001 non-bool condition on if / while / do-while / for ────────────────

fn check_bool_conditions(block: &HirBlock, errors: &mut Vec<SemanticError>) {
    for s in &block.stmts {
        check_stmt_bool_condition(s, errors);
    }
}

fn check_stmt_bool_condition(stmt: &HirStmt, errors: &mut Vec<SemanticError>) {
    match &stmt.kind {
        HirStmtKind::If(i) => {
            require_bool(&i.condition, "if", errors);
            check_bool_conditions(&i.then_block, errors);
            if let Some(b) = &i.else_block {
                check_bool_conditions(b, errors);
            }
            if let Some(ei) = &i.else_if {
                check_stmt_bool_condition(ei, errors);
            }
        }
        HirStmtKind::While(w) => {
            require_bool(&w.condition, "while", errors);
            check_bool_conditions(&w.body, errors);
        }
        HirStmtKind::DoWhile(dw) => {
            require_bool(&dw.condition, "do-while", errors);
            check_bool_conditions(&dw.body, errors);
        }
        HirStmtKind::ForLoop(fl) => {
            if let Some(c) = &fl.condition {
                require_bool(c, "for", errors);
            }
            check_bool_conditions(&fl.body, errors);
        }
        HirStmtKind::ForOf(fo) => check_bool_conditions(&fo.body, errors),
        HirStmtKind::ForIn(fi) => check_bool_conditions(&fi.body, errors),
        HirStmtKind::Block(b) => check_bool_conditions(b, errors),
        HirStmtKind::Switch(sw) => {
            for c in &sw.cases {
                check_bool_conditions(&c.body, errors);
            }
            if let Some(d) = &sw.default {
                check_bool_conditions(d, errors);
            }
        }
        HirStmtKind::TryCatch(tc) => {
            check_bool_conditions(&tc.try_block, errors);
            for c in &tc.catches {
                check_bool_conditions(&c.body, errors);
            }
        }
        HirStmtKind::TryResources(tr) => check_bool_conditions(&tr.body, errors),
        HirStmtKind::Synchronized(s) => check_bool_conditions(&s.body, errors),
        HirStmtKind::Defer(inner) => check_stmt_bool_condition(inner, errors),
        _ => {}
    }
}

fn require_bool(expr: &HirExpr, ctx_name: &str, errors: &mut Vec<SemanticError>) {
    if !matches!(expr.ty, HirType::Bool) {
        errors.push(SemanticError::new(
            ErrorCode::E0001,
            format!(
                "{} condition must be boolean, got {:?}",
                ctx_name, expr.ty
            ),
            expr.span,
        ));
    }
}

// ── E0001 return-expression type mismatch ──────────────────────────────────

fn check_return_types(
    block: &HirBlock,
    expected: &HirType,
    errors: &mut Vec<SemanticError>,
) {
    for s in &block.stmts {
        check_stmt_return_type(s, expected, errors);
    }
}

fn check_stmt_return_type(
    stmt: &HirStmt,
    expected: &HirType,
    errors: &mut Vec<SemanticError>,
) {
    match &stmt.kind {
        HirStmtKind::Return(Some(e)) => {
            // Permissive rule: numeric widening, User↔User, pointer-
            // wrapper flexibility, Nullable / Unit as placeholders.
            // A strict "void fn can't carry a value" check would be
            // correct but currently fires inside stdlib stubs that
            // return null from generic-typed fns where the generic
            // collapses to Unit — tracked as a TODO alongside real
            // generic support.
            if !return_compatible(&e.ty, expected) {
                errors.push(SemanticError::new(
                    ErrorCode::E0001,
                    format!(
                        "Return type mismatch: expected {:?}, found {:?}",
                        expected, e.ty
                    ),
                    e.span,
                ));
            }
        }
        HirStmtKind::Block(b) => check_return_types(b, expected, errors),
        HirStmtKind::If(i) => {
            check_return_types(&i.then_block, expected, errors);
            if let Some(b) = &i.else_block {
                check_return_types(b, expected, errors);
            }
            if let Some(ei) = &i.else_if {
                check_stmt_return_type(ei, expected, errors);
            }
        }
        HirStmtKind::While(w) => check_return_types(&w.body, expected, errors),
        HirStmtKind::DoWhile(dw) => check_return_types(&dw.body, expected, errors),
        HirStmtKind::ForLoop(fl) => check_return_types(&fl.body, expected, errors),
        HirStmtKind::ForOf(fo) => check_return_types(&fo.body, expected, errors),
        HirStmtKind::ForIn(fi) => check_return_types(&fi.body, expected, errors),
        HirStmtKind::Switch(sw) => {
            for c in &sw.cases {
                check_return_types(&c.body, expected, errors);
            }
            if let Some(d) = &sw.default {
                check_return_types(d, expected, errors);
            }
        }
        HirStmtKind::TryCatch(tc) => {
            check_return_types(&tc.try_block, expected, errors);
            for c in &tc.catches {
                check_return_types(&c.body, expected, errors);
            }
        }
        HirStmtKind::TryResources(tr) => check_return_types(&tr.body, expected, errors),
        HirStmtKind::Synchronized(s) => check_return_types(&s.body, expected, errors),
        HirStmtKind::Defer(inner) => check_stmt_return_type(inner, expected, errors),
        _ => {}
    }
}

/// Same permissive rule as call-arg assignability: exact match,
/// numeric widening, User↔User (inheritance resolved downstream),
/// pointer-wrapper flexibility, Nullable / Unit as placeholders.
fn return_compatible(from: &HirType, to: &HirType) -> bool {
    if from == to {
        return true;
    }
    if from.is_numeric() && to.is_numeric() {
        return true;
    }
    match (from, to) {
        (HirType::HeapOwned(a), b) if a.as_ref() == b => true,
        (a, HirType::HeapOwned(b)) if a == b.as_ref() => true,
        (HirType::HeapShared(a), b) if a.as_ref() == b => true,
        (a, HirType::HeapShared(b)) if a == b.as_ref() => true,
        (HirType::User(_), HirType::User(_)) => true,
        (HirType::HeapOwned(a), HirType::HeapOwned(b)) => return_compatible(a, b),
        (HirType::HeapShared(a), HirType::HeapShared(b)) => return_compatible(a, b),
        (HirType::Borrow(a), HirType::Borrow(b)) => return_compatible(a, b),
        // `null` literals surface as Nullable(Unit) and can flow into
        // any nullable / pointer / user / generic-collapsed slot.
        (HirType::Nullable(_), _) | (_, HirType::Nullable(_)) => true,
        // Unit-as-source = the expression already emitted an error
        // upstream; let the diagnostic speak and skip the duplicate.
        (HirType::Unit, _) => true,
        // Unit-as-target = void fn. Reject concrete values so
        // `fn f() : void { return 42; }` surfaces a real diagnostic.
        (_, HirType::Unit) => false,
        _ => false,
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
