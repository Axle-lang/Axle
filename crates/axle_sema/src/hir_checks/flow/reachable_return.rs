//! **E0001 missing return statement** — every path through a non-Unit
//! function must end on a `return`, `throw`, or tail expression.
//!
//! The structural termination walk lives in
//! [`axle_hir::control_flow::block_terminates`] (shared with
//! `hir_passes::drop_insertion`, which calls it with `tail_is_exit =
//! false`). Here `tail_is_exit = true`: a block's tail expression is the
//! function's implicit return value, so it counts as termination.

use crate::error::SemanticError;
use crate::pretty::pretty_type;
use axle_hir::{HirFunction, HirTypeDef, TypeId};

/// Emit `E0001 missing return statement` if the function body
/// doesn't terminate on every path.
pub(super) fn check_function(
    f: &HirFunction,
    types: &[(TypeId, HirTypeDef)],
    errors: &mut Vec<SemanticError>,
) {
    // The structural termination walk is shared with
    // `hir_passes::drop_insertion` via `axle_hir::control_flow`; here a
    // tail expression IS the function's implicit return, so
    // `tail_is_exit = true`.
    if !axle_hir::control_flow::block_terminates(&f.body, true) {
        errors.push(SemanticError::missing_return(
            &f.name,
            &pretty_type(types, &f.return_type),
            f.span,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirIfStmt, HirNodeId, HirStmt,
        HirStmtKind, HirType,
    };

    fn sp() -> Span {
        Span::dummy()
    }

    fn unit_call_expr() -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), HirType::Unit, HirExprKind::Error)
    }

    fn fun(body: HirBlock) -> HirFunction {
        HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::I32,
            body,
            span: sp(),
            ..Default::default()
        }
    }

    fn check(body: HirBlock) -> Vec<SemanticError> {
        let mut errors = Vec::new();
        check_function(&fun(body), &[], &mut errors);
        errors
    }

    /// A body whose only stmt is `Expression(_)` (no `result`) must
    /// NOT count as terminating: statement-position expressions are
    /// side-effects only, the implicit-return value lives in
    /// `block.result`.
    #[test]
    fn expression_stmt_alone_does_not_terminate_block() {
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(unit_call_expr()),
                sp(),
            )],
            sp(),
        );
        let errs = check(body);
        assert!(
            errs.iter().any(|e| e.message.contains("missing a return")),
            "expected missing-return diag, got {:?}",
            errs
        );
    }

    /// Companion: an expression-stmt followed by no tail / return is
    /// still rejected even when several stmts precede it.
    #[test]
    fn trailing_expression_stmt_does_not_terminate() {
        let body = HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Expression(unit_call_expr()), sp()),
                HirStmt::new(HirStmtKind::Expression(unit_call_expr()), sp()),
            ],
            sp(),
        );
        let errs = check(body);
        assert!(
            errs.iter().any(|e| e.message.contains("missing a return")),
            "expected missing-return diag, got {:?}",
            errs
        );
    }

    /// `if` whose `then` returns but `else` is absent does NOT
    /// terminate. The top-level `iter().any` scan must not see the
    /// nested `Return` inside the `If` arm and falsely accept the body.
    #[test]
    fn if_only_then_returns_does_not_terminate() {
        let then_block = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(1),
                    sp(),
                    HirType::I32,
                    HirExprKind::IntLiteral(1),
                ))),
                sp(),
            )],
            sp(),
        );
        let cond = HirExpr::new(
            HirNodeId::new(2),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block,
                else_block: None,
                else_if: None,
            }),
            sp(),
        );
        let body = HirBlock::new(vec![if_stmt], sp());
        let errs = check(body);
        assert!(
            errs.iter().any(|e| e.message.contains("missing a return")),
            "expected missing-return diag, got {:?}",
            errs
        );
    }

    /// `while (true) {}` with no break diverges — the function
    /// "returns" in the never-falls-through sense. Without the While
    /// arm in `stmt_terminates` this would falsely report E0001.
    #[test]
    fn while_true_without_break_terminates() {
        let cond = HirExpr::new(
            sp_node(),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let body = HirBlock::new(vec![], sp());
        let while_stmt = HirStmt::new(
            HirStmtKind::While(axle_hir::HirWhileStmt {
                condition: cond,
                body,
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
            }),
            sp(),
        );
        let outer = HirBlock::new(vec![while_stmt], sp());
        assert!(check(outer).is_empty());
    }

    /// `while (true) { let _ = { break; 0 }; }` — the break is buried
    /// inside an Expression-statement carrying a Block expr, but
    /// `body_can_break` must still observe it.
    #[test]
    fn while_true_with_break_inside_block_expr_does_not_terminate() {
        let cond = HirExpr::new(
            sp_node(),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let inner_block = HirBlock::new(vec![HirStmt::new(HirStmtKind::Break, sp())], sp());
        let block_expr = HirExpr::new(
            sp_node(),
            sp(),
            HirType::Unit,
            HirExprKind::Block(Box::new(inner_block)),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(block_expr), sp())],
            sp(),
        );
        let while_stmt = HirStmt::new(
            HirStmtKind::While(axle_hir::HirWhileStmt {
                condition: cond,
                body,
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
            }),
            sp(),
        );
        let outer = HirBlock::new(vec![while_stmt], sp());
        let errs = check(outer);
        assert!(
            errs.iter().any(|e| e.message.contains("missing a return")),
            "expected missing-return diag (loop can break via nested \
             block expr), got {:?}",
            errs
        );
    }

    /// `while (true) { break; }` does fall through; the body has a
    /// top-level break so we must still demand a return.
    #[test]
    fn while_true_with_break_does_not_terminate() {
        let cond = HirExpr::new(
            sp_node(),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let inner = HirBlock::new(vec![HirStmt::new(HirStmtKind::Break, sp())], sp());
        let while_stmt = HirStmt::new(
            HirStmtKind::While(axle_hir::HirWhileStmt {
                condition: cond,
                body: inner,
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
            }),
            sp(),
        );
        let outer = HirBlock::new(vec![while_stmt], sp());
        let errs = check(outer);
        assert!(
            errs.iter().any(|e| e.message.contains("missing a return")),
            "expected missing-return diag, got {:?}",
            errs
        );
    }

    /// `while (x) {}` (non-literal condition) is treated as possibly
    /// terminating — we have no proof it never breaks out. Demand
    /// a return after.
    #[test]
    fn while_variable_condition_does_not_terminate() {
        let cond_var = HirExpr::new(
            sp_node(),
            sp(),
            HirType::Bool,
            HirExprKind::Local(axle_hir::LocalId::new(0)),
        );
        let body = HirBlock::new(vec![], sp());
        let while_stmt = HirStmt::new(
            HirStmtKind::While(axle_hir::HirWhileStmt {
                condition: cond_var,
                body,
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
            }),
            sp(),
        );
        let outer = HirBlock::new(vec![while_stmt], sp());
        let errs = check(outer);
        assert!(
            errs.iter().any(|e| e.message.contains("missing a return")),
            "expected missing-return diag, got {:?}",
            errs
        );
    }

    fn sp_node() -> HirNodeId {
        HirNodeId::new(0)
    }

    /// `do { … } while (true)` without break diverges — mirror of
    /// the existing `while (true)` case.
    #[test]
    fn do_while_true_without_break_terminates() {
        let cond = HirExpr::new(
            sp_node(),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let body = HirBlock::new(vec![], sp());
        let dw = HirStmt::new(
            HirStmtKind::DoWhile(axle_hir::HirDoWhileStmt {
                body,
                condition: cond,
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
            }),
            sp(),
        );
        let outer = HirBlock::new(vec![dw], sp());
        assert!(check(outer).is_empty());
    }

    /// `for (;;) { … }` (no condition) diverges — canonical
    /// C-style infinite loop.
    #[test]
    fn for_no_condition_without_break_terminates() {
        let body = HirBlock::new(vec![], sp());
        let fl = HirStmt::new(
            HirStmtKind::ForLoop(axle_hir::HirForLoopStmt {
                init: None,
                condition: None,
                update: None,
                body,
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
            }),
            sp(),
        );
        let outer = HirBlock::new(vec![fl], sp());
        assert!(check(outer).is_empty());
    }

    /// Sanity: a body with a top-level `return` IS terminating.
    #[test]
    fn top_level_return_terminates() {
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::I32,
                    HirExprKind::IntLiteral(0),
                ))),
                sp(),
            )],
            sp(),
        );
        assert!(check(body).is_empty());
    }

    fn return_one() -> HirStmt {
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(2),
                sp(),
                HirType::I32,
                HirExprKind::IntLiteral(1),
            ))),
            sp(),
        )
    }

    /// `synchronized (lock) { return 1; }` as the sole statement of an
    /// `i32` function terminates — the body returns on every path. The
    /// wrapper must recurse into its body, not be classified as
    /// non-terminating (which would emit a spurious E0001).
    #[test]
    fn synchronized_returning_body_terminates() {
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Synchronized(axle_hir::HirSynchronizedStmt {
                    lock: None,
                    body: HirBlock::new(vec![return_one()], sp()),
                }),
                sp(),
            )],
            sp(),
        );
        assert!(
            check(body).is_empty(),
            "synchronized whose body returns must terminate the function"
        );
    }

    /// `try (r = …) { return 1; }` as the sole statement terminates —
    /// tested directly here because `unsupported_features` rejects
    /// try-resources upstream, so the flow check is otherwise never
    /// exercised on it.
    #[test]
    fn try_resources_returning_body_terminates() {
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::TryResources(axle_hir::HirTryResourcesStmt {
                    resources: vec![],
                    body: HirBlock::new(vec![return_one()], sp()),
                }),
                sp(),
            )],
            sp(),
        );
        assert!(
            check(body).is_empty(),
            "try-resources whose body returns must terminate the function"
        );
    }
}
