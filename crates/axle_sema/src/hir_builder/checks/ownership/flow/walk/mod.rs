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
    for deferred in frame.into_iter().rev() {
        stmt::walk_stmt(t, &deferred, state);
    }
}
