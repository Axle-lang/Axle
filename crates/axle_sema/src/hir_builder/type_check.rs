//! HIR-based type-flow checks.
//!
//! Audit V4 §18 Phase G.6. Ports the remaining pass2_typecheck /
//! pass2_resolution diagnostics to HIR walkers so those passes can
//! retire cleanly:
//!
//! - **E0009 "Missing return value"**: bare `return;` inside a
//!   function whose declared return type is non-Unit.
//! - **E0001 "missing a return statement"**: non-Unit function whose
//!   body doesn't terminate on every path.
//! - **E0008 / E0013 "break/continue outside loop"**.
//! - **E0001 non-bool condition on `if` / `while` / `do-while`**.
//! - **E0001 return-type mismatch**: a `return expr;` whose
//!   expression type is incompatible with the enclosing function's
//!   declared return type.
//!
//! Audit v5 Phase J / §17: the four independent walkers used to
//! open-code ~300 lines of exhaustive `match` cascades. Each is now
//! a ~20-line `HirVisit` implementation with recursion delegated to
//! `walk_hir_stmt` / `walk_hir_block`.

use crate::error::{ErrorCode, SemanticError};
use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirProgram, HirStmt, HirStmtKind, HirType};

pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for f in &program.functions {
        if f.is_native {
            continue;
        }
        if is_non_unit(&f.return_type) {
            // Bare `return;` is only illegal in non-void fns.
            let mut bare = BareReturnChecker { errors };
            bare.visit_block(&f.body);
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
        BreakContinueChecker {
            loop_depth: 0,
            errors,
        }
        .visit_block(&f.body);
        BoolConditionChecker { errors }.visit_block(&f.body);
        ReturnTypeChecker {
            expected: &f.return_type,
            errors,
        }
        .visit_block(&f.body);
    }
}

fn is_non_unit(ty: &HirType) -> bool {
    !matches!(ty, HirType::Unit)
}

// ── E0001 non-bool condition on if / while / do-while / for ────────────────

struct BoolConditionChecker<'a> {
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> HirVisit for BoolConditionChecker<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::If(i) => require_bool(&i.condition, "if", self.errors),
            HirStmtKind::While(w) => require_bool(&w.condition, "while", self.errors),
            HirStmtKind::DoWhile(dw) => require_bool(&dw.condition, "do-while", self.errors),
            HirStmtKind::ForLoop(fl) => {
                if let Some(c) = &fl.condition {
                    require_bool(c, "for", self.errors);
                }
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }
}

fn require_bool(expr: &HirExpr, ctx_name: &str, errors: &mut Vec<SemanticError>) {
    if !matches!(expr.ty, HirType::Bool) {
        errors.push(SemanticError::new(
            ErrorCode::E0001,
            format!("{} condition must be boolean, got {:?}", ctx_name, expr.ty),
            expr.span,
        ));
    }
}

// ── E0001 return-expression type mismatch ──────────────────────────────────

struct ReturnTypeChecker<'a> {
    expected: &'a HirType,
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> HirVisit for ReturnTypeChecker<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(e)) = &stmt.kind {
            if !return_compatible(&e.ty, self.expected) {
                self.errors.push(SemanticError::new(
                    ErrorCode::E0001,
                    format!(
                        "Return type mismatch: expected {:?}, found {:?}",
                        self.expected, e.ty
                    ),
                    e.span,
                ));
            }
        }
        walk_hir_stmt(self, stmt);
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

struct BreakContinueChecker<'a> {
    loop_depth: u32,
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> HirVisit for BreakContinueChecker<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::Break if self.loop_depth == 0 => {
                self.errors.push(SemanticError::break_outside_loop(stmt.span));
            }
            HirStmtKind::Continue if self.loop_depth == 0 => {
                self.errors
                    .push(SemanticError::continue_outside_loop(stmt.span));
            }
            // Bump depth inside loop bodies so nested break/continue
            // resolve against the innermost loop.
            HirStmtKind::While(w) => {
                self.loop_depth += 1;
                walk_hir_block(self, &w.body);
                self.loop_depth -= 1;
                return;
            }
            HirStmtKind::DoWhile(dw) => {
                self.loop_depth += 1;
                walk_hir_block(self, &dw.body);
                self.loop_depth -= 1;
                return;
            }
            HirStmtKind::ForLoop(fl) => {
                // for init / cond / update run *around* the body; their
                // break/continue would belong to an enclosing loop.
                if let Some(init) = &fl.init {
                    self.visit_stmt(init);
                }
                self.loop_depth += 1;
                walk_hir_block(self, &fl.body);
                self.loop_depth -= 1;
                return;
            }
            HirStmtKind::ForOf(fo) => {
                self.loop_depth += 1;
                walk_hir_block(self, &fo.body);
                self.loop_depth -= 1;
                return;
            }
            HirStmtKind::ForIn(fi) => {
                self.loop_depth += 1;
                walk_hir_block(self, &fi.body);
                self.loop_depth -= 1;
                return;
            }
            HirStmtKind::Switch(sw) => {
                // `break` inside a switch case targets the switch, not an
                // enclosing loop — treat switch bodies as loop-like scopes.
                self.loop_depth += 1;
                for c in &sw.cases {
                    walk_hir_block(self, &c.body);
                }
                if let Some(d) = &sw.default {
                    walk_hir_block(self, d);
                }
                self.loop_depth -= 1;
                return;
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }
}

// ── E0009: bare return with non-void fn ────────────────────────────────────

struct BareReturnChecker<'a> {
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> HirVisit for BareReturnChecker<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(stmt.kind, HirStmtKind::Return(None)) {
            self.errors.push(SemanticError::new(
                ErrorCode::E0009,
                "Missing return value",
                stmt.span,
            ));
        }
        walk_hir_stmt(self, stmt);
    }
}

// ── Missing-return-statement: does every path exit via return/throw? ───────

fn block_terminates(block: &HirBlock) -> bool {
    let stmts = &block.stmts;
    if stmts.is_empty() {
        return block.result.is_some();
    }
    // Any return / throw anywhere guarantees at least one path exits.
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
        // Tail expression = implicit return (Axle semantics).
        HirStmtKind::Expression(_) => true,
        _ => false,
    }
}
