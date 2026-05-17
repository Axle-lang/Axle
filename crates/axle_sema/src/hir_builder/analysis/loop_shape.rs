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
//! Audit `AXLE_HIR_AUDIT_REPORT.md` §3.3 — the analysis was
//! previously running at codegen time via
//! `body_contains_outer_continue` /  `stmt_has_outer_continue` in
//! `crates/axle_codegen/src/hir_codegen/loops/range.rs`. Moving here
//! keeps codegen a transcriber: every loop kind reads a single
//! `bool` instead of recursing through the body.

use axle_hir::{HirBlock, HirProgram, HirStmt, HirStmtKind};

/// Run the loop-shape analysis over every function body in
/// `program`, mutating each `HirForOfStmt` / `HirForInStmt` in place
/// with the correct `has_outer_continue` value.
pub fn compute(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        annotate_block(&mut f.body);
    }
}

fn annotate_block(block: &mut HirBlock) {
    for stmt in &mut block.stmts {
        annotate_stmt(stmt);
    }
    if let Some(tail) = block.result.as_mut() {
        // The block's tail expression may itself contain nested
        // loops via `Block` / `If` / etc.; we only flag for-loops at
        // statement positions today. Tail loops aren't supported as
        // expressions, so this branch is a no-op for now — kept for
        // forward compatibility.
        let _ = tail;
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
        // Leaf / non-loop-bearing variants.
        _ => {}
    }
}

/// `true` when `block` reaches a `continue` that targets THIS loop
/// (i.e. not a nested inner loop). Same recursive shape as the
/// codegen helper that previously lived in `loops/range.rs`, kept
/// minimal — every nested `While` / `DoWhile` / `For*` swallows its
/// own `continue`, so we don't recurse into them.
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
        // Leaves.
        _ => false,
    }
}
