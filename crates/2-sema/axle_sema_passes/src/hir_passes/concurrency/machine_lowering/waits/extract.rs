//! Suspension-shape helpers — the pure statement analysis the segmenter uses
//! to recognise an await site (`<lvalue> = await <fut>` / bare `await`, with or
//! without a deadline) and to
//! emit the machine's `return;` terminators. Kept beside the segmenter so its
//! dispatch builder stays focused on the state machine itself.

use axle_diagnostics::Span;
use axle_hir_core::verdict::SuspensionKind;

use axle_hir::expr::{
    HirAssignExpr, HirAwait, HirAwaitTimeout, HirExpr, HirExprKind, HirLValue, UnwindEdge,
};
use axle_hir::stmt::{HirBlock, HirIfStmt, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

/// A bare `return;` node. The suspend yield, the re-entry guard's early
/// yield, the machine's fall-off terminator, and the dispatch fallback
/// all emit this same span-carrying statement.
pub(super) fn return_none(span: Span) -> HirStmt {
    HirStmt::new(HirStmtKind::Return(None), span)
}

/// A statement the segmenter cuts the body at: `<target> = <wait>;`, or a bare
/// `<wait>;` with no target.
pub(super) struct Suspension {
    pub(super) target: Option<HirLValue>,
    pub(super) wait: Wait,
}

/// `await <future>`, or `await <future>.timeout(ms)` with the deadline it ends at.
///
/// `unwind` is the edge `drop_insertion` stamped on the node. It moves to the
/// re-entry minted in its place, or the locals it names would leak when the
/// awaited work throws.
pub(super) struct Wait {
    pub(super) future: HirExpr,
    pub(super) deadline: Option<HirExpr>,
    pub(super) unwind: UnwindEdge,
}

impl Suspension {
    /// Read `stmt` as a suspension, or give it back untouched.
    pub(super) fn of(stmt: HirStmt) -> Result<Self, Box<HirStmt>> {
        let span = stmt.span;
        let refused = |kind| Box::new(HirStmt::new(kind, span));
        match stmt.kind {
            HirStmtKind::Expression(expr) => {
                Self::of_expr(expr).map_err(|expr| refused(HirStmtKind::Expression(*expr)))
            }
            kind => Err(refused(kind)),
        }
    }

    fn of_expr(expr: HirExpr) -> Result<Self, Box<HirExpr>> {
        match expr.kind {
            HirExprKind::Assign(HirAssignExpr { target, value }) => match Wait::of(*value) {
                Ok(wait) => Ok(Suspension {
                    target: Some(target),
                    wait,
                }),
                Err(value) => Err(Box::new(HirExpr {
                    kind: HirExprKind::Assign(HirAssignExpr { target, value }),
                    ..expr
                })),
            },
            kind => {
                let wait = Wait::of(HirExpr { kind, ..expr })?;
                Ok(Suspension { target: None, wait })
            }
        }
    }
}

impl Wait {
    /// Take `expr` apart as a wait, or give it back untouched.
    fn of(expr: HirExpr) -> Result<Self, Box<HirExpr>> {
        match expr.kind {
            HirExprKind::Await(HirAwait { future, unwind }) => Ok(Wait {
                future: *future,
                deadline: None,
                unwind,
            }),
            HirExprKind::AwaitTimeout(HirAwaitTimeout {
                future,
                deadline,
                unwind,
            }) => Ok(Wait {
                future: *future,
                deadline: Some(*deadline),
                unwind,
            }),
            kind => Err(Box::new(HirExpr { kind, ..expr })),
        }
    }
}

/// `true` when a wait lives anywhere inside the statement.
pub(super) fn stmt_contains_await(stmt: &HirStmt) -> bool {
    struct WaitFinder {
        found: bool,
    }
    impl HirVisit for WaitFinder {
        fn visit_expr(&mut self, e: &HirExpr) {
            self.found |= e.suspension_point() == SuspensionKind::LeavesFrame;
            walk_hir_expr(self, e);
        }
    }
    let mut finder = WaitFinder { found: false };
    walk_hir_stmt(&mut finder, stmt);
    finder.found
}

/// `if (condition) { stmts }`
pub(super) fn only_if(condition: HirExpr, stmts: Vec<HirStmt>, span: Span) -> HirStmt {
    HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition,
            then_block: HirBlock::new(stmts, span),
            else_arm: None,
        }),
        span,
    )
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::LocalId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::HirAwait;

    use super::super::super::test_hir::{
        assign, await_carrying, await_of, expr, expr_stmt, future_call, int_expr, one_cleanup,
    };
    use super::*;

    const AWAITED: u32 = 1;
    const PLAIN: i128 = 5;

    #[test]
    fn test_suspension_of_bare_await_has_no_target() {
        let Suspension { target, wait } = Suspension::of(expr_stmt(await_carrying(
            future_call(AWAITED),
            one_cleanup(),
        )))
        .expect("a bare `await f;` is the uniform suspension shape");
        assert!(target.is_none(), "a bare await has no assignment target");
        assert_eq!(
            wait.unwind.cleanups().len(),
            1,
            "the await's unwind edge travels out with the future"
        );
        assert!(
            matches!(wait.future.ty, HirType::Future(_)),
            "the future expression is unwrapped from the await"
        );
    }

    #[test]
    fn test_suspension_of_assign_await_keeps_target() {
        let assign = assign(
            HirLValue::Local(LocalId::new(0)),
            await_carrying(future_call(AWAITED), one_cleanup()),
        );
        let Suspension { target, wait } =
            Suspension::of(expr_stmt(assign)).expect("`x = await f;` is a suspension");
        assert!(
            matches!(target, Some(HirLValue::Local(_))),
            "the store target survives to become the re-entry assignment"
        );
        assert_eq!(
            wait.unwind.cleanups().len(),
            1,
            "the assign's value await keeps its unwind edge through extraction"
        );
        assert!(matches!(wait.future.ty, HirType::Future(_)));
    }

    #[test]
    fn test_suspension_of_non_await_returns_statement() {
        // `x = 5;` — an assignment whose value is not an await.
        let assign = assign(HirLValue::Local(LocalId::new(0)), int_expr(PLAIN));
        assert!(
            Suspension::of(expr_stmt(assign)).is_err(),
            "a non-await statement is handed back untouched, not split"
        );
    }

    const DEADLINE: i128 = 40;

    /// `await f.timeout(ms)`, its deadline a literal and its unwind edge stamped.
    fn timed_wait() -> HirExpr {
        let HirExprKind::Await(HirAwait { future, unwind }) =
            await_carrying(future_call(AWAITED), one_cleanup()).kind
        else {
            panic!("`await_carrying` builds an await");
        };
        let deadline = expr(HirExprKind::IntLiteral(DEADLINE), HirType::I64);
        expr(
            HirExprKind::AwaitTimeout(HirAwaitTimeout {
                future,
                deadline: Box::new(deadline),
                unwind,
            }),
            HirType::I32,
        )
    }

    #[test]
    fn test_suspension_of_a_plain_await_has_no_deadline() {
        let suspension = Suspension::of(expr_stmt(await_of(future_call(AWAITED))));
        assert!(suspension.is_ok_and(|s| s.wait.deadline.is_none()));
    }

    #[test]
    fn test_suspension_of_a_timed_wait_keeps_its_deadline_and_its_edge() {
        let Suspension { target, wait } =
            Suspension::of(expr_stmt(timed_wait())).expect("a timed wait is a suspension");
        assert!(target.is_none());
        assert!(matches!(wait.future.kind, HirExprKind::Call(_)));
        assert!(matches!(
            wait.deadline.map(|deadline| deadline.kind),
            Some(HirExprKind::IntLiteral(DEADLINE))
        ));
        assert_eq!(wait.unwind.cleanups().len(), 1);
    }

    /// A refused statement is the one handed in: same span, same value.
    #[test]
    fn test_suspension_of_a_statement_that_is_no_expression_hands_it_back() {
        let span = Span::new(3, 9);
        let refused = Suspension::of(HirStmt::new(HirStmtKind::Break, span));
        let Err(stmt) = refused else {
            panic!("`break;` is no wait");
        };
        assert!(matches!(stmt.kind, HirStmtKind::Break));
        assert_eq!(stmt.span, span);
    }

    #[test]
    fn test_stmt_contains_await_detects_a_timed_wait() {
        assert!(stmt_contains_await(&expr_stmt(timed_wait())));
    }

    #[test]
    fn test_stmt_contains_await_detects_nested_await() {
        assert!(stmt_contains_await(&expr_stmt(await_of(future_call(
            AWAITED
        )))));
    }

    #[test]
    fn test_stmt_contains_await_false_for_plain_statement() {
        let plain = expr_stmt(int_expr(PLAIN));
        assert!(!stmt_contains_await(&plain));
    }
}
