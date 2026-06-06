//! Per-block divergence gate for the cleanup walker.
//!
//! [`super::Walker::rewrite_block`] appends scope-exit decs at a block's
//! fall-through — but only when control can actually reach it. A trailing
//! statement that diverges already flushed every in-scope dec through
//! `emit_exit_decs` at its inner exit, so a dec appended *after* it would
//! be unreachable IR (and would trip `hir_checks::flow::reachable_return`
//! with a spurious missing-return — e.g. a body ending in
//! `unsafe { return … }`, lowered to a returning `HirStmtKind::Block`).
//!
//! The structural "every path returns / throws / diverges" walk is the
//! one shared with `reachable_return`, via
//! [`axle_hir::control_flow::stmt_terminates`] — called here with
//! `tail_is_exit = false` (a tail expression is a fall-through value the
//! dec-hoist still runs before, not an exit). On top of it a bare
//! `break` / `continue` also leaves the current block (their loop-scoped
//! decs are emitted by `emit_loop_exit_decs`), so they count as a last
//! statement that exits even though they do not leave the function.

use axle_hir::{HirStmt, HirStmtKind};

/// `true` when control cannot fall through past `stmt` to the point where
/// `rewrite_block` would append scope-exit decs.
pub(super) fn stmt_exits(stmt: &HirStmt) -> bool {
    matches!(stmt.kind, HirStmtKind::Break | HirStmtKind::Continue)
        || axle_hir::control_flow::stmt_terminates(stmt, false)
}
