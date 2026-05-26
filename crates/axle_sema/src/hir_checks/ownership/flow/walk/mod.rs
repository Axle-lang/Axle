//! Recursive walker — drives the lattice through statements and
//! expressions. Branch joins (`if` / `Switch` / `Ternary`) clone
//! the state per arm and `meet` the results; loop bodies iterate
//! to fixpoint with a hard cap of 8 turns.
//!
//! Split across siblings so each visitor stays under a single
//! screen:
//! - this file owns the top-level `walk_block` entry plus the
//!   per-call dispatch into [`stmt::walk_stmt`] and
//!   [`expr::walk_expr`].
//! - [`stmt`] / [`expr`] hold the giant statement/expression match
//!   arms.
//! - [`branches`] holds the loop-fixpoint + switch-fold helpers and
//!   the local-collector that supports them.

mod branches;
mod expr;
mod stmt;

use super::state::State;
use super::tracker::Tracker;
use axle_hir::HirBlock;

pub(crate) fn walk_block(t: &mut Tracker<'_>, block: &HirBlock, state: &mut State) {
    // Defers introduced inside the block stack onto a fresh frame ;
    // at scope exit the frame drains LIFO so each deferred body is
    // walked on the post-scope state, matching the runtime fire
    // order of `defer`.
    t.deferred_frames.push(Vec::new());
    for s in &block.stmts {
        stmt::walk_stmt(t, s, state);
    }
    if let Some(result) = &block.result {
        expr::walk_expr(t, result, state);
    }
    let frame = t.deferred_frames.pop().unwrap_or_default();
    drain_deferred_frame(t, frame, state);
}

/// Walk a popped deferred frame LIFO. Each deferred body gets its
/// own fresh frame pushed before the walk so a nested
/// `defer { defer { … } }` lands on its own scope rather than
/// leaking onto the enclosing block's frame (which has already been
/// popped) or silently dropping (when no outer frame exists).
/// The recursion matches `defer`'s nesting depth ; loop / branch
/// blocks inside a deferred body have their own `walk_block` calls
/// that handle their frames independently.
fn drain_deferred_frame(t: &mut Tracker<'_>, frame: Vec<axle_hir::HirStmt>, state: &mut State) {
    for deferred in frame.into_iter().rev() {
        t.deferred_frames.push(Vec::new());
        stmt::walk_stmt(t, &deferred, state);
        let inner = t.deferred_frames.pop().unwrap_or_default();
        drain_deferred_frame(t, inner, state);
    }
}
