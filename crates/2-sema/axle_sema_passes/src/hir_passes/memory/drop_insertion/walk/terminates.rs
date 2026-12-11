//! Per-block divergence gate for the cleanup walker.
//!
//! `walk::walker::Walker::rewrite_block` appends scope-exit decs at a block's
//! fall-through — but only when control can actually reach it. A trailing
//! statement that diverges leaves no fall-through to run them on: a `return` /
//! `throw` flushed every in-scope dec through `emit_exit_decs` at its inner
//! exit, and a call that never returns ends the process, so nothing is owed.
//!
//! A dec appended *after* either would be unreachable IR (and would trip
//! `hir_checks::flow::reachable_return` with a spurious missing-return — e.g. a
//! body ending in `unsafe { return … }`, lowered to a returning
//! `HirStmtKind::Block`).
//!
//! The structural "every path returns / throws / diverges" walk is the one
//! shared with `reachable_return`, via [`HirStmt::terminates`] — called here
//! with `TailExpression::FallsThrough` (a tail expression is a fall-through
//! value the dec-hoist still runs before, not an exit).
//!
//! On top of it a bare `break` / `continue` also leaves the current block
//! (their loop-scoped decs are emitted by `emit_loop_exit_decs`), so they count
//! as a last statement that exits even though they do not leave the function.

use axle_hir::query::control_flow::TailExpression;
use axle_hir::stmt::{HirStmt, HirStmtKind};

/// `true` when control cannot fall through past `stmt` to the point where
/// `rewrite_block` would append scope-exit decs.
pub(in super::super) fn stmt_exits(stmt: &HirStmt) -> bool {
    matches!(stmt.kind, HirStmtKind::Break | HirStmtKind::Continue)
        || stmt.terminates(TailExpression::FallsThrough)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::stmt::{HirBlock, HirElse, HirIfStmt};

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

    /// A block whose last statement returns cannot fall through to the scope's
    /// fall-through releases, so the block as a statement exits.
    fn returning_block() -> HirBlock {
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(int_lit())), sp())],
            sp(),
        )
    }

    /// A block that ends in an ordinary expression falls through.
    fn falling_block() -> HirBlock {
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(int_lit()), sp())],
            sp(),
        )
    }

    fn if_stmt(then_block: HirBlock, else_arm: Option<HirElse>) -> HirStmt {
        let condition = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition,
                then_block,
                else_arm,
            }),
            sp(),
        )
    }

    /// A `{ return … }` block used as a statement leaves no fall-through, so the
    /// decs its frame owes were flushed at the `return` and none is appended.
    #[test]
    fn test_stmt_exits_block_ending_in_return_is_true() {
        assert!(stmt_exits(&HirStmt::new(
            HirStmtKind::Block(returning_block()),
            sp()
        )));
    }

    /// The same block shape ending in an ordinary expression does fall through,
    /// so the scope-exit decs must follow it.
    #[test]
    fn test_stmt_exits_block_that_falls_through_is_false() {
        assert!(!stmt_exits(&HirStmt::new(
            HirStmtKind::Block(falling_block()),
            sp()
        )));
    }

    /// An `if` whose both branches return cannot fall through. The gate reaches
    /// that through `terminates`, not by treating every `if` as a statement that
    /// leaves.
    #[test]
    fn test_stmt_exits_if_with_both_branches_returning_is_true() {
        let stmt = if_stmt(returning_block(), Some(HirElse::Block(returning_block())));
        assert!(stmt_exits(&stmt));
    }

    /// An `if` with no `else` falls through when its condition is false, so the
    /// scope-exit decs must be appended after it.
    #[test]
    fn test_stmt_exits_if_without_else_is_false() {
        assert!(!stmt_exits(&if_stmt(returning_block(), None)));
    }

    /// An `if` that returns on one path and falls through on the other is not an
    /// exit: a gate that looked only at the `then` branch would drop the decs of
    /// the path that continues.
    #[test]
    fn test_stmt_exits_if_with_a_falling_else_is_false() {
        let stmt = if_stmt(returning_block(), Some(HirElse::Block(falling_block())));
        assert!(!stmt_exits(&stmt));
    }
}
