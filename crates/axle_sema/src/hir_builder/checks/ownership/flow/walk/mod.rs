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
    for s in &block.stmts {
        stmt::walk_stmt(t, s, state);
    }
    if let Some(result) = &block.result {
        expr::walk_expr(t, result, state);
    }
}
