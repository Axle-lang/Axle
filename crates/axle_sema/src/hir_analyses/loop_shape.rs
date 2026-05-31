//! Per-loop "body reaches an outer continue" analysis.
//!
//! Sets [`axle_hir::HirForOfStmt::has_outer_continue`] (and the
//! `HirForInStmt` equivalent) so codegen's range-loop builder can
//! pick the right emission shape:
//!
//! * `has_outer_continue = true`  → emit a dedicated `update_bb` so
//!   the `continue` has a stable basic block to branch to before
//!   the induction increment.
//! * `has_outer_continue = false` → fold the increment into the
//!   body tail, saving a basic block and a latch branch.
//!
//! Running the analysis in sema (rather than during codegen) keeps
//! codegen a transcriber: every loop kind reads a single `bool`
//! instead of recursing through the body.

use axle_hir::{HirBlock, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind};

/// Run the loop-shape analysis over every function body in
/// `program`, mutating each `HirForOfStmt` / `HirForInStmt` in place
/// with the correct `has_outer_continue` value.
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        annotate_block(&mut f.body);
    }
}

fn annotate_block(block: &mut HirBlock) {
    for stmt in &mut block.stmts {
        annotate_stmt(stmt);
    }
    // A for-loop is a statement, never an expression, so it cannot
    // appear directly in `block.result`. It can still be reached
    // transitively through expression variants that nest blocks
    // (`Block`, `If`, `Match`); walk into them so a for-loop buried
    // in a tail-position diamond still gets annotated.
    if let Some(tail) = block.result.as_deref_mut() {
        annotate_expr(tail);
    }
}

fn annotate_expr(expr: &mut HirExpr) {
    match &mut expr.kind {
        HirExprKind::Block(b) => annotate_block(b),
        HirExprKind::If(cond) => {
            annotate_expr(&mut cond.then_expr);
            annotate_expr(&mut cond.else_expr);
        }
        HirExprKind::Match(m) => {
            for arm in m.arms.iter_mut() {
                annotate_expr(&mut arm.body);
                if let Some(g) = arm.guard.as_mut() {
                    annotate_expr(g);
                }
            }
        }
        // Every other expression variant either has no nested block
        // (literals, locals, BinaryOp, …) or carries blocks that
        // can't host a `for` statement (Lambda is rejected by sema's
        // unsupported-features check before this pass runs).
        _ => {}
    }
}

fn annotate_stmt(stmt: &mut HirStmt) {
    match &mut stmt.kind {
        HirStmtKind::ForOf(fos) => {
            annotate_block(&mut fos.body);
            fos.has_outer_continue = body_contains_outer_continue(&fos.body);
        }
        HirStmtKind::ForIn(fis) => {
            annotate_block(&mut fis.body);
            fis.has_outer_continue = body_contains_outer_continue(&fis.body);
        }
        HirStmtKind::ForLoop(fl) => annotate_block(&mut fl.body),
        HirStmtKind::While(w) => annotate_block(&mut w.body),
        HirStmtKind::DoWhile(dw) => annotate_block(&mut dw.body),
        HirStmtKind::If(i) => {
            annotate_block(&mut i.then_block);
            if let Some(eb) = i.else_block.as_mut() {
                annotate_block(eb);
            }
            if let Some(ei) = i.else_if.as_deref_mut() {
                annotate_stmt(ei);
            }
        }
        HirStmtKind::Switch(s) => {
            for c in s.cases.iter_mut() {
                annotate_block(&mut c.body);
            }
            if let Some(d) = s.default.as_mut() {
                annotate_block(d);
            }
        }
        HirStmtKind::TryCatch(tc) => {
            annotate_block(&mut tc.try_block);
            for c in tc.catches.iter_mut() {
                annotate_block(&mut c.body);
            }
        }
        HirStmtKind::TryResources(tr) => annotate_block(&mut tr.body),
        HirStmtKind::Synchronized(s) => annotate_block(&mut s.body),
        HirStmtKind::Block(b) => annotate_block(b),
        HirStmtKind::Defer(inner) => annotate_stmt(inner),
        // Leaf / non-loop-bearing variants — nothing to annotate.
        // Enumerated explicitly (no wildcard) so a new `HirStmtKind`
        // that could host a loop forces a descent decision here.
        HirStmtKind::VariableDecl(_)
        | HirStmtKind::Expression(_)
        | HirStmtKind::Return(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Throw(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::Unset(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => {}
    }
}

/// `true` when `block` reaches a `continue` that targets THIS loop
/// (i.e. not a nested inner loop). Kept minimal — every nested
/// `While` / `DoWhile` / `For*` swallows its own `continue`, so this
/// does not recurse into them.
fn body_contains_outer_continue(block: &HirBlock) -> bool {
    block.stmts.iter().any(stmt_has_outer_continue)
}

fn stmt_has_outer_continue(stmt: &HirStmt) -> bool {
    match &stmt.kind {
        HirStmtKind::Continue => true,
        HirStmtKind::Block(b) => body_contains_outer_continue(b),
        HirStmtKind::If(i) => {
            body_contains_outer_continue(&i.then_block)
                || i.else_block
                    .as_ref()
                    .is_some_and(body_contains_outer_continue)
                || i.else_if.as_deref().is_some_and(stmt_has_outer_continue)
        }
        HirStmtKind::Switch(s) => {
            s.cases
                .iter()
                .any(|c| body_contains_outer_continue(&c.body))
                || s.default.as_ref().is_some_and(body_contains_outer_continue)
        }
        HirStmtKind::TryCatch(t) => {
            body_contains_outer_continue(&t.try_block)
                || t.catches
                    .iter()
                    .any(|c| body_contains_outer_continue(&c.body))
        }
        HirStmtKind::TryResources(t) => body_contains_outer_continue(&t.body),
        HirStmtKind::Synchronized(s) => body_contains_outer_continue(&s.body),
        HirStmtKind::Defer(inner) => stmt_has_outer_continue(inner),
        // Nested loops swallow their own `continue` — don't recurse.
        HirStmtKind::While(_)
        | HirStmtKind::DoWhile(_)
        | HirStmtKind::ForLoop(_)
        | HirStmtKind::ForOf(_)
        | HirStmtKind::ForIn(_) => false,
        // Leaves — cannot reach a `continue`. Enumerated explicitly
        // (no wildcard) so a new `HirStmtKind` forces a decision here.
        HirStmtKind::VariableDecl(_)
        | HirStmtKind::Expression(_)
        | HirStmtKind::Return(_)
        | HirStmtKind::Break
        | HirStmtKind::Throw(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::Unset(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => false,
    }
}
