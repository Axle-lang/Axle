//! Recursive walker — drives the lattice through statements and
//! expressions. Branch joins (`if` / `Ternary`) clone
//! the state per arm and `meet` the results; a loop is iterated as the cycle
//! it is (header test, body, latch) to a fixpoint within a turn bound argued from the loop's size;
//! a handler is entered from the join of its `try`'s raising sites.
//!
//! Split across siblings so each visitor stays under a single
//! screen:
//! - this file owns the top-level `walk_block` entry plus the
//!   per-call dispatch into [`stmt::walk_stmt`] and
//!   [`expr::walk_expr`].
//! - [`stmt`] / [`expr`] hold the giant statement/expression match
//!   arms.
//! - [`branches`] holds the loop-cycle fixpoint and
//!   the local-collector that supports it.

mod branches;
mod expr;
mod stmt;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::HirBlock;

use axle_sema_kernel::dataflow::handler_entry::HandlerLattice;

use super::state::State;
use super::tracker::Tracker;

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

/// Walk `block` under `state`, then forget the block's own scope-locals: a
/// binding declared inside a scoped block (an `if` / `try` / `catch` /
/// `finally` / `synchronized` body) does not escape it, so a later branch
/// `meet` must not see it. Pairing the walk with the forget in one call
/// removes the "walked but forgot to forget" hazard when a new
/// scoped-block-bearing `HirStmtKind` is added — the exhaustive `walk_stmt`
/// match forces handling the walk, but cannot force the forget tail.
pub(crate) fn walk_scoped_block(t: &mut Tracker<'_>, block: &HirBlock, state: &mut State) {
    walk_block(t, block, state);
    let mut locals: Vec<LocalId> = Vec::new();
    branches::collect_block_locals(block, &mut locals);
    t.leave_scope(state, &locals);
}

/// Walk a branch-arm expression into `state`, then forget any locals
/// the arm's own block scope declared. A binding introduced inside one
/// alternative of a `match` / `ternary` / `null-coalesce` does not
/// escape it, so a later `meet` must not observe it — the exact
/// arm-local hygiene the `if` statement gets from [`walk_scoped_block`],
/// applied uniformly to the expression-level joins (flow-lattice.md).
/// Non-block arm bodies declare no locals, so the forget is a no-op.
pub(crate) fn walk_branch_body(t: &mut Tracker<'_>, expr: &HirExpr, state: &mut State) {
    expr::walk_expr(t, expr, state);
    if let HirExprKind::Block(b) = &expr.kind {
        let mut locals: Vec<LocalId> = Vec::new();
        branches::collect_block_locals(b, &mut locals);
        t.leave_scope(state, &locals);
    }
}

/// Walk a `try`'s protected block and hand back the states at its raising
/// sites — the entries a handler can be reached from.
///
/// Control leaves the block wherever a call, an allocation or a `throw` can
/// raise, so a `catch` seeded from the pre-`try` state alone reads as live a
/// binding the block already consumed. The collector is opened before the walk
/// and closed after it, so a `try` nested inside keeps its own raise sites; one
/// with no clause hands them to the enclosing collector, which is where the
/// exception keeps travelling.
///
/// The block's own `let` bindings do not exist in the handler, so their states
/// are forgotten from every raise state before it is returned — the same
/// arm-local hygiene the branch joins apply.
pub(crate) fn walk_protected_block(
    t: &mut Tracker<'_>,
    block: &HirBlock,
    state: &mut State,
) -> Vec<State> {
    t.open_raise_scope();
    walk_scoped_block(t, block, state);
    let mut raises = t.close_raise_scope();
    let mut locals: Vec<LocalId> = Vec::new();
    branches::collect_block_locals(block, &mut locals);
    for raise in &mut raises {
        raise.forget_local_keys(&locals);
    }
    raises
}

/// Meet a sequence of branch post-states into their join. `None` for an
/// empty sequence (a `match` with zero arms — the caller then leaves the
/// entry state untouched). One shared fold so every multi-arm join
/// (`match`, `match-type`, `try`/`catch`) collapses through the same
/// `meet` reduction rather than re-spelling the accumulator by hand.
pub(crate) fn meet_all(branches: impl IntoIterator<Item = State>) -> Option<State> {
    State::merge(branches.into_iter().collect())
}

/// Walk a popped deferred frame LIFO. Each deferred body gets its
/// own fresh frame pushed before the walk so a nested
/// `defer { defer { … } }` lands on its own scope rather than
/// leaking onto the enclosing block's frame (which has already been
/// popped) or silently dropping (when no outer frame exists).
/// The recursion matches `defer`'s nesting depth ; loop / branch
/// blocks inside a deferred body have their own `walk_block` calls
/// that handle their frames independently.
fn drain_deferred_frame(
    t: &mut Tracker<'_>,
    frame: Vec<axle_hir::stmt::HirStmt>,
    state: &mut State,
) {
    for deferred in frame.into_iter().rev() {
        t.deferred_frames.push(Vec::new());
        stmt::walk_stmt(t, &deferred, state);
        let inner = t.deferred_frames.pop().unwrap_or_default();
        drain_deferred_frame(t, inner, state);
    }
}
