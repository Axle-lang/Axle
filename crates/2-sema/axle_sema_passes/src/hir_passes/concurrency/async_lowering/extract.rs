//! Suspension-shape helpers — the pure statement analysis the segmenter uses
//! to recognise an await site (`<lvalue> = await <fut>` / bare `await`) and to
//! emit the machine's `return;` terminators. Kept beside the segmenter so its
//! dispatch builder stays focused on the state machine itself.

use axle_diagnostics::Span;

use axle_hir::expr::{HirAssignExpr, HirAwait, HirExpr, HirExprKind, HirLValue, UnwindEdge};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor;

/// A bare `return;` node. The suspend yield, the re-entry guard's early
/// yield, the machine's fall-off terminator, and the dispatch fallback
/// all emit this same span-carrying statement.
pub(super) fn return_none(span: Span) -> HirStmt {
    HirStmt::new(HirStmtKind::Return(None), span)
}

/// Try to consume `stmt` as the uniform suspension shape
/// (`<lvalue> = await <fut>` or bare `await <fut>`); give the
/// statement back untouched when it isn't one.
///
/// Returns the original `Await` expression's own unwind edge alongside the
/// unwrapped future. `drop_insertion` stamped it on the node before this pass,
/// and the segmenter mints a brand-new `Await` for the re-entry suspension
/// point — the edge travels to that fresh node, so the owned locals it names
/// are released on the post-await unwind edge instead of leaking.
pub(super) fn try_extract_suspension(
    stmt: HirStmt,
) -> Result<(Option<HirLValue>, UnwindEdge, HirExpr), Box<HirStmt>> {
    let span = stmt.span;
    match stmt.kind {
        HirStmtKind::Expression(e) => {
            let HirExpr {
                id,
                span: e_span,
                ty,
                kind,
            } = e;
            match kind {
                HirExprKind::Await(aw) => {
                    let HirAwait { future, unwind, .. } = aw;
                    Ok((None, unwind, *future))
                }
                HirExprKind::Assign(a) => {
                    let HirAssignExpr { target, value } = a;
                    let HirExpr {
                        id: v_id,
                        span: v_span,
                        ty: v_ty,
                        kind: v_kind,
                    } = *value;
                    match v_kind {
                        HirExprKind::Await(aw) => {
                            let HirAwait { future, unwind, .. } = aw;
                            Ok((Some(target), unwind, *future))
                        }
                        other => Err(Box::new(HirStmt::new(
                            HirStmtKind::Expression(HirExpr::new(
                                id,
                                e_span,
                                ty,
                                HirExprKind::Assign(HirAssignExpr {
                                    target,
                                    value: Box::new(HirExpr::new(v_id, v_span, v_ty, other)),
                                }),
                            )),
                            span,
                        ))),
                    }
                }
                other => Err(Box::new(HirStmt::new(
                    HirStmtKind::Expression(HirExpr::new(id, e_span, ty, other)),
                    span,
                ))),
            }
        }
        other => Err(Box::new(HirStmt::new(other, span))),
    }
}

/// `true` when any await lives anywhere inside the statement.
pub(super) fn stmt_contains_await(stmt: &HirStmt) -> bool {
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};
    struct AwaitFinder {
        found: bool,
    }
    impl HirVisit for AwaitFinder {
        fn visit_expr(&mut self, e: &HirExpr) {
            if matches!(e.kind, HirExprKind::Await(_)) {
                self.found = true;
            }
            visitor::walk_hir_expr(self, e);
        }
    }
    let mut finder = AwaitFinder { found: false };
    walk_hir_stmt(&mut finder, stmt);
    finder.found
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirAwait, HirCallExpr, HirCallTarget};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn node() -> HirNodeId {
        HirNodeId::new(0)
    }

    /// A `Future<i32>`-typed call — the shape a normalised await wraps.
    fn future_call() -> HirExpr {
        HirExpr::new(
            node(),
            sp(),
            HirType::Future(Box::new(HirType::I32)),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn await_of(fut: HirExpr) -> HirExpr {
        HirExpr::new(
            node(),
            sp(),
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(fut),
                unwind: Default::default(),
            }),
        )
    }

    /// The same await, carrying a non-empty unwind edge — the shape a raising
    /// site takes after `drop_insertion` stamps it.
    fn await_of_carrying(fut: HirExpr) -> HirExpr {
        let mut unwind = UnwindEdge::default();
        unwind.set(
            vec![HirStmt::new(HirStmtKind::Break, sp())],
            axle_hir_core::ids::CleanupSetId::UNSHAREABLE,
        );
        HirExpr::new(
            node(),
            sp(),
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(fut),
                unwind,
            }),
        )
    }

    fn expr_stmt(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), sp())
    }

    #[test]
    fn test_try_extract_suspension_bare_await_has_no_target() {
        let (target, unwind, fut) =
            try_extract_suspension(expr_stmt(await_of_carrying(future_call())))
                .expect("a bare `await f;` is the uniform suspension shape");
        assert!(target.is_none(), "a bare await has no assignment target");
        assert_eq!(
            unwind.cleanups().len(),
            1,
            "the await's unwind edge travels out with the future"
        );
        assert!(
            matches!(fut.ty, HirType::Future(_)),
            "the future expression is unwrapped from the await"
        );
    }

    #[test]
    fn test_try_extract_suspension_assign_await_keeps_target() {
        let assign = HirExpr::new(
            node(),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(await_of_carrying(future_call())),
            }),
        );
        let (target, unwind, fut) =
            try_extract_suspension(expr_stmt(assign)).expect("`x = await f;` is a suspension");
        assert!(
            matches!(target, Some(HirLValue::Local(_))),
            "the store target survives to become the re-entry assignment"
        );
        assert_eq!(
            unwind.cleanups().len(),
            1,
            "the assign's value await keeps its unwind edge through extraction"
        );
        assert!(matches!(fut.ty, HirType::Future(_)));
    }

    #[test]
    fn test_try_extract_suspension_non_await_returns_statement() {
        // `x = 5;` — an assignment whose value is not an await.
        let assign = HirExpr::new(
            node(),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(HirExpr::new(
                    node(),
                    sp(),
                    HirType::I32,
                    HirExprKind::IntLiteral(5),
                )),
            }),
        );
        assert!(
            try_extract_suspension(expr_stmt(assign)).is_err(),
            "a non-await statement is handed back untouched, not split"
        );
    }

    #[test]
    fn test_stmt_contains_await_detects_nested_await() {
        assert!(stmt_contains_await(&expr_stmt(await_of(future_call()))));
    }

    #[test]
    fn test_stmt_contains_await_false_for_plain_statement() {
        let plain = expr_stmt(HirExpr::new(
            node(),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(5),
        ));
        assert!(!stmt_contains_await(&plain));
    }
}
