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

use axle_hir::visitor::{walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{HirBlock, HirProgram, HirStmt, HirStmtKind};

/// Run the loop-shape analysis over every function body in
/// `program`, mutating each `HirForOfStmt` / `HirForInStmt` in place
/// with the correct `has_outer_continue` value.
pub(crate) fn run(program: &mut HirProgram) {
    let mut annotator = LoopShapeAnnotator;
    for f in program.functions.iter_mut() {
        annotator.visit_block(&mut f.body);
    }
}

struct LoopShapeAnnotator;

impl HirVisitMut for LoopShapeAnnotator {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        // Recurse first (post-order) so nested loops are annotated
        // before the enclosing one; the canonical walk also reaches a
        // for-loop buried in a tail-position block-expression diamond.
        walk_hir_stmt_mut(self, stmt);
        match &mut stmt.kind {
            HirStmtKind::ForOf(fos) => {
                fos.has_outer_continue = body_contains_outer_continue(&fos.body);
            }
            HirStmtKind::ForIn(fis) => {
                fis.has_outer_continue = body_contains_outer_continue(&fis.body);
            }
            _ => {}
        }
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
