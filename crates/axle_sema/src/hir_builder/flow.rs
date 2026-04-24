//! Control-flow validity + reachability checks.
//!
//! Split out of `type_check.rs` (coherence P-02 / F-02) so the
//! file name matches the audit grouping the walkers belong to:
//!
//! - **E0001 non-bool condition on `if` / `while` / `do-while` /
//!   `for`** — `BoolConditionChecker`.
//! - **E0008 / E0013 `break` / `continue` outside loop/switch** —
//!   `BreakContinueChecker`.
//! - **E0009 "Missing return value"** — `BareReturnChecker`
//!   (a bare `return;` in a non-void function).
//! - **E0001 "Function … missing a return statement"** —
//!   driven by the reachability helpers `block_terminates` /
//!   `stmt_terminates`.
//!
//! The type-compatibility check for `return e` lives next door in
//! `return_type::ReturnTypeChecker` — it's a genuine type rule, not a
//! control-flow rule. Keep the two together in `build_with_ctx`
//! but in separate files so "where is break-outside-loop enforced?"
//! and "where is return-type-mismatch enforced?" are two-second
//! navigation questions.

use crate::error::SemanticError;
use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirProgram, HirStmt, HirStmtKind, HirType};

/// Run every control-flow walker in this module against `program`.
/// Mirrors `return_type::check`'s loop; called alongside it from
/// `build_with_ctx`.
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
                errors.push(SemanticError::missing_return(
                    &f.name,
                    &format!("{:?}", f.return_type),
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
        errors.push(SemanticError::non_bool_condition(
            ctx_name,
            &format!("{:?}", expr.ty),
            expr.span,
        ));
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
            self.errors.push(SemanticError::missing_return_value(stmt.span));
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
