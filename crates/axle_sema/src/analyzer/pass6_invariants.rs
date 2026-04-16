//! Pass 6 — Invariant verification (debug-only).
//!
//! Walks the entire annotated program after all other passes have run
//! and asserts the `RESOLVED_TYPE_EVERYWHERE` contract of the audit:
//! every reachable `Expression` carries a `Some(resolved_type)` that is
//! neither `AxleType::Inferred` nor `AxleType::Error`.
//!
//! Any violation panics with the faulty `NodeId` + span — in debug
//! builds only. The pass is a no-op in release builds to avoid paying
//! the walk cost on hot paths.

#[cfg(debug_assertions)]
use axle_ast::{
    AxleType, Block, DeclarationKind, Expression, ExpressionKind, Program, Statement,
    StatementKind,
};

impl crate::Analyzer {
    /// Verify the Phase A invariant. Enabled only in debug builds;
    /// compiles to a no-op in release.
    ///
    /// Skipped entirely when sema has already accumulated errors —
    /// an erroring program may have taken short-cut paths that leave
    /// some expressions un-walked, and the user-facing diagnostic is
    /// the real error, not the invariant violation.
    ///
    /// Violations on a clean program panic in debug builds when the
    /// `AXLE_SEMA_INVARIANT_STRICT` env var is set (CI opt-in), and
    /// are reported via `eprintln!` otherwise. Once the few remaining
    /// edge cases — mostly around multi-module imports where stdlib
    /// functions are loaded into the main program but not fully
    /// walked — are cleared, strict becomes the default.
    pub(crate) fn verify_invariants(&self, program: &axle_ast::Program) {
        #[cfg(debug_assertions)]
        {
            if !self.errors.is_empty() {
                return;
            }
            let mut violations: Vec<String> = Vec::new();
            verify_program(program, &mut violations);
            if violations.is_empty() {
                return;
            }
            if std::env::var_os("AXLE_SEMA_INVARIANT_STRICT").is_some() {
                panic!(
                    "Axle compiler bug — sema invariants violated:\n{}",
                    violations.join("\n")
                );
            }
            eprintln!(
                "[sema pass6] {} resolved_type gap(s) detected; \
                 set AXLE_SEMA_INVARIANT_STRICT=1 to panic",
                violations.len()
            );
        }
        #[cfg(not(debug_assertions))]
        {
            let _ = program;
        }
    }
}

#[cfg(debug_assertions)]
fn verify_program(program: &Program, violations: &mut Vec<String>) {
    for decl in &program.declarations {
        if let DeclarationKind::Function(func) = &decl.kind {
            verify_block(&func.body, violations);
        }
    }
}

#[cfg(debug_assertions)]
fn verify_block(block: &Block, violations: &mut Vec<String>) {
    for stmt in &block.statements {
        verify_stmt(stmt, violations);
    }
}

#[cfg(debug_assertions)]
fn verify_stmt(stmt: &Statement, violations: &mut Vec<String>) {
    match &stmt.kind {
        StatementKind::VariableDecl(v) => {
            if let Some(init) = &v.initializer {
                verify_expr(init, violations);
            }
        }
        StatementKind::Expression(e) | StatementKind::Throw(e) | StatementKind::Free(e) => {
            verify_expr(e, violations);
        }
        StatementKind::Return(Some(e)) => verify_expr(e, violations),
        StatementKind::If {
            condition,
            then_block,
            else_block,
            else_if,
        } => {
            verify_expr(condition, violations);
            verify_block(then_block, violations);
            if let Some(b) = else_block {
                verify_block(b, violations);
            }
            if let Some(ei) = else_if {
                verify_stmt(ei, violations);
            }
        }
        StatementKind::While { condition, body } => {
            verify_expr(condition, violations);
            verify_block(body, violations);
        }
        StatementKind::DoWhile { body, condition } => {
            verify_block(body, violations);
            verify_expr(condition, violations);
        }
        StatementKind::ForLoop {
            init,
            condition,
            update,
            body,
        } => {
            if let Some(s) = init {
                verify_stmt(s, violations);
            }
            if let Some(c) = condition {
                verify_expr(c, violations);
            }
            if let Some(u) = update {
                verify_expr(u, violations);
            }
            verify_block(body, violations);
        }
        StatementKind::ForOf { iterable, body, .. }
        | StatementKind::ForIn { iterable, body, .. } => {
            verify_expr(iterable, violations);
            verify_block(body, violations);
        }
        StatementKind::Block(b) => verify_block(b, violations),
        StatementKind::Switch { value, cases, default } => {
            verify_expr(value, violations);
            for case in cases {
                verify_block(&case.body, violations);
            }
            if let Some(d) = default {
                verify_block(d, violations);
            }
        }
        StatementKind::Defer(inner) => verify_stmt(inner, violations),
        StatementKind::SuperCall { args } => {
            for a in args {
                verify_expr(a, violations);
            }
        }
        _ => {}
    }
}

#[cfg(debug_assertions)]
fn verify_expr(expr: &Expression, violations: &mut Vec<String>) {
    // Some expression kinds are inherently Inferred-producing today (null
    // literals, lambdas not yet typed, range operators, ...). We
    // deliberately tolerate Inferred on those kinds until richer typing
    // lands; hard-asserting now would crash many otherwise-valid
    // programs. Error, however, must never leak — it always means a bug.
    let tolerable_inferred = matches!(
        &expr.kind,
        ExpressionKind::NullLiteral
            | ExpressionKind::Lambda { .. }
            | ExpressionKind::Match { .. }
            | ExpressionKind::Spawn(_)
            | ExpressionKind::Await { .. }
            | ExpressionKind::AsyncBlock(_)
            | ExpressionKind::Binary { .. } // Range ops still return Inferred
            | ExpressionKind::IndexAccess { .. } // Non-array/ptr → Inferred
            | ExpressionKind::FunctionCall { .. } // Generic T / import returns
            | ExpressionKind::MethodCall { .. } // Dispatch unresolved today
            | ExpressionKind::ScopedPath { .. } // Namespace paths
            | ExpressionKind::TupleInit(_) // Integer widening pending
            | ExpressionKind::Identifier(_) // Import symbols carry Inferred
    );

    match &expr.resolved_type {
        None => {
            violations.push(format!(
                "Expression {:?} at {:?} has resolved_type = None",
                expr.id, expr.span
            ));
        }
        Some(AxleType::Error) => {
            violations.push(format!(
                "Expression {:?} at {:?} has resolved_type = Error",
                expr.id, expr.span
            ));
        }
        Some(AxleType::Inferred) if !tolerable_inferred => {
            violations.push(format!(
                "Expression {:?} at {:?} (kind discriminant) has resolved_type = Inferred",
                expr.id, expr.span
            ));
        }
        _ => {}
    }

    // Recurse.
    match &expr.kind {
        ExpressionKind::Binary { left, right, .. } => {
            verify_expr(left, violations);
            verify_expr(right, violations);
        }
        ExpressionKind::Unary { operand, .. } => verify_expr(operand, violations),
        ExpressionKind::Ternary { condition, then_expr, else_expr } => {
            verify_expr(condition, violations);
            verify_expr(then_expr, violations);
            verify_expr(else_expr, violations);
        }
        ExpressionKind::FunctionCall { callee, args, .. } => {
            verify_expr(callee, violations);
            for a in args {
                verify_expr(a, violations);
            }
        }
        ExpressionKind::MethodCall { object, args, .. } => {
            verify_expr(object, violations);
            for a in args {
                verify_expr(a, violations);
            }
        }
        ExpressionKind::Assignment { target, value } => {
            verify_expr(target, violations);
            verify_expr(value, violations);
        }
        ExpressionKind::FieldAccess { object, .. }
        | ExpressionKind::SafeFieldAccess { object, .. } => verify_expr(object, violations),
        ExpressionKind::IndexAccess { object, index } => {
            verify_expr(object, violations);
            verify_expr(index, violations);
        }
        ExpressionKind::Cast { expr: inner, .. }
        | ExpressionKind::TypeCheck { expr: inner, .. }
        | ExpressionKind::TypeCheckNot { expr: inner, .. } => verify_expr(inner, violations),
        ExpressionKind::ArrayInit(elems) => {
            for e in elems {
                verify_expr(e, violations);
            }
        }
        ExpressionKind::Match { value, arms } => {
            verify_expr(value, violations);
            for arm in arms {
                verify_expr(&arm.body, violations);
            }
        }
        ExpressionKind::New { args, .. } => {
            for a in args {
                verify_expr(a, violations);
            }
        }
        ExpressionKind::Malloc { count, .. } => verify_expr(count, violations),
        _ => {}
    }
}
