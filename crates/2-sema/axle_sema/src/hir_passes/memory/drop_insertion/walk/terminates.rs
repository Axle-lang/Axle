//! Per-block divergence gate for the cleanup walker.
//!
//! `walk::walker::Walker::rewrite_block` appends scope-exit decs at a block's
//! fall-through — but only when control can actually reach it. A trailing
//! statement that diverges leaves no fall-through to run them on: a `return` /
//! `throw` flushed every in-scope dec through `emit_exit_decs` at its inner exit,
//! and a call that never returns ends the process, so nothing is owed. A dec
//! appended *after* either would be unreachable IR (and would trip
//! `hir_checks::flow::reachable_return` with a spurious missing-return — e.g. a
//! body ending in `unsafe { return … }`, lowered to a returning
//! `HirStmtKind::Block`).
//!
//! The structural "every path returns / throws / diverges" walk is the
//! one shared with `reachable_return`, via
//! `HirStmt::terminates` — called here with
//! `TailExpression::FallsThrough` (a tail expression is a fall-through value the
//! dec-hoist still runs before, not an exit). On top of it a bare
//! `break` / `continue` also leaves the current block (their loop-scoped
//! decs are emitted by `emit_loop_exit_decs`), so they count as a last
//! statement that exits even though they do not leave the function.

use axle_hir::control_flow::TailExpression;
use axle_hir::{HirStmt, HirStmtKind};

/// `true` when control cannot fall through past `stmt` to the point where
/// `rewrite_block` would append scope-exit decs.
pub(in super::super) fn stmt_exits(stmt: &HirStmt) -> bool {
    matches!(stmt.kind, HirStmtKind::Break | HirStmtKind::Continue)
        || stmt.terminates(TailExpression::FallsThrough)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{HirExpr, HirExprKind, HirNodeId, HirType};

    use super::*;

    fn sp() -> Span {
        Span::dummy()
    }

    fn int_lit() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        )
    }

    /// A `break` exits the current block (its loop-scoped decs are
    /// emitted separately), so no scope-exit dec is appended after it.
    #[test]
    fn test_stmt_exits_break_is_true() {
        assert!(stmt_exits(&HirStmt::new(HirStmtKind::Break, sp())));
    }

    /// A `continue` likewise leaves the current block.
    #[test]
    fn test_stmt_exits_continue_is_true() {
        assert!(stmt_exits(&HirStmt::new(HirStmtKind::Continue, sp())));
    }

    /// A `return` terminates the function, so control cannot fall through
    /// to the scope-exit dec append point.
    #[test]
    fn test_stmt_exits_return_is_true() {
        assert!(stmt_exits(&HirStmt::new(
            HirStmtKind::Return(Some(int_lit())),
            sp()
        )));
    }

    /// A plain expression statement does not exit — control falls through,
    /// so the scope-exit decs must be appended after it.
    #[test]
    fn test_stmt_exits_expression_is_false() {
        assert!(!stmt_exits(&HirStmt::new(
            HirStmtKind::Expression(int_lit()),
            sp()
        )));
    }
}
