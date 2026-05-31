//! **E0001 missing return statement** — every path through a non-Unit
//! function must end on a `return`, `throw`, or tail expression.
//!
//! `block_terminates` / `stmt_terminates` walk the HIR structurally:
//! a block terminates if any top-level statement is `return` / `throw`,
//! or its last statement structurally terminates (recursively for
//! blocks / `if`-chains), or it carries a tail-expression in
//! `block.result`. The top-level `iter().any` scan stays sound because
//! `block.rs::lower_stmts_with_dead_code_check` already diagnoses
//! anything emitted after a top-level terminator.

use crate::error::SemanticError;
use crate::pretty::pretty_type;
use axle_hir::{HirBlock, HirExprKind, HirFunction, HirStmt, HirStmtKind, HirTypeDef, TypeId};

/// Emit `E0001 missing return statement` if the function body
/// doesn't terminate on every path.
pub(super) fn check_function(
    f: &HirFunction,
    types: &[(TypeId, HirTypeDef)],
    errors: &mut Vec<SemanticError>,
) {
    if !block_terminates(&f.body) {
        errors.push(SemanticError::missing_return(
            &f.name,
            &pretty_type(types, &f.return_type),
            f.span,
        ));
    }
}

fn block_terminates(block: &HirBlock) -> bool {
    let stmts = &block.stmts;
    if stmts.is_empty() {
        return block.result.is_some();
    }
    // Any top-level return / throw guarantees the block exits there.
    // Nested returns (inside `if` arms etc.) are not seen here — they
    // are handled recursively via `stmt_terminates` on the last stmt.
    if stmts
        .iter()
        .any(|s| matches!(s.kind, HirStmtKind::Return(_) | HirStmtKind::Throw(_)))
    {
        return true;
    }
    // The early return at the top guards `stmts.is_empty()`, so the
    // `if let Some` is just a defensive shape — no expect() needed.
    if let Some(last) = stmts.last() {
        stmt_terminates(last) || block.result.is_some()
    } else {
        block.result.is_some()
    }
}

fn stmt_terminates(stmt: &HirStmt) -> bool {
    match &stmt.kind {
        HirStmtKind::Return(_) | HirStmtKind::Throw(_) => true,
        HirStmtKind::Block(b) => block_terminates(b),
        HirStmtKind::If(i) => {
            let then_ok = block_terminates(&i.then_block);
            let else_ok = if let Some(b) = &i.else_block {
                block_terminates(b)
            } else if let Some(ei) = &i.else_if {
                stmt_terminates(ei)
            } else {
                false
            };
            then_ok && else_ok
        }
        // `try { … } catch e : T { … } finally { … }` terminates when the
        // try-block terminates AND every catch arm terminates: a
        // propagating exception lands in a catch, and a catch that returns
        // means that path leaves the function. A missing catch leaves the
        // exception unhandled — that's a Throw-style termination, covered
        // by `block_terminates`'s body scan. A `finally` that itself
        // terminates (its own `return` / `throw`) overrides everything —
        // it runs last on every path, so the whole construct terminates.
        HirStmtKind::TryCatch(tc) => {
            tc.finally_block.as_ref().is_some_and(block_terminates)
                || (block_terminates(&tc.try_block)
                    && tc.catches.iter().all(|c| block_terminates(&c.body)))
        }
        // `try (r = …) { … }` and `synchronized (lock) { … }` are
        // transparent wrappers: the function terminates iff their body
        // does (a body whose every path returns leaves the function).
        // Recurse into the body, mirroring `body_can_break`. Classifying
        // them as non-terminating yields a spurious E0001 on a function
        // whose only path is a returning try-resources / synchronized.
        HirStmtKind::TryResources(tr) => block_terminates(&tr.body),
        HirStmtKind::Synchronized(s) => block_terminates(&s.body),
        // `while (true) { … }` with no `break` reachable from the
        // body's top level never falls through — the function "ends"
        // here in the divergence sense. Without this arm a
        // `fn f() : i32 { while (true) { do(); } }` got a spurious
        // E0001 even though no return is possible.
        HirStmtKind::While(w) => {
            matches!(w.condition.kind, HirExprKind::BoolLiteral(true)) && !body_can_break(&w.body)
        }
        // `do { … } while (true)` — symmetric to the While(true) arm.
        HirStmtKind::DoWhile(dw) => {
            matches!(dw.condition.kind, HirExprKind::BoolLiteral(true)) && !body_can_break(&dw.body)
        }
        // C-style `for (init; ; update) { … }` — no condition is the
        // canonical infinite-loop idiom, same shape as `while (true)`.
        HirStmtKind::ForLoop(fl) => fl.condition.is_none() && !body_can_break(&fl.body),
        // Statement-expressions are side-effects only. The block's
        // tail-expression — the implicit return — lives in
        // `HirBlock::result`, not in the statement list.
        HirStmtKind::Expression(_) => false,
        // None of these terminate the function on their own. A loop
        // with a normal exit condition can fall through, so `ForOf` /
        // `ForIn` are non-terminating here. Enumerated explicitly (no
        // wildcard) so a new `HirStmtKind` forces a decision here.
        HirStmtKind::VariableDecl(_)
        | HirStmtKind::ForOf(_)
        | HirStmtKind::ForIn(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Defer(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::Unset(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => false,
    }
}

/// True iff `block` contains a `Break` reachable *at this loop's
/// nesting level* — i.e. ignoring `Break`s inside nested loops, which
/// target their own loop, not ours. Conservative: any `Break` we can't
/// definitively assign to a nested loop is assumed to target us.
fn body_can_break(block: &HirBlock) -> bool {
    block.stmts.iter().any(stmt_can_break)
}

fn stmt_can_break(stmt: &HirStmt) -> bool {
    match &stmt.kind {
        HirStmtKind::Break => true,
        HirStmtKind::Block(b) => body_can_break(b),
        HirStmtKind::If(i) => {
            body_can_break(&i.then_block)
                || i.else_block.as_ref().is_some_and(body_can_break)
                || i.else_if.as_deref().is_some_and(stmt_can_break)
        }
        HirStmtKind::TryCatch(tc) => {
            body_can_break(&tc.try_block)
                || tc.catches.iter().any(|c| body_can_break(&c.body))
                || tc.finally_block.as_ref().is_some_and(body_can_break)
        }
        HirStmtKind::TryResources(tr) => body_can_break(&tr.body),
        HirStmtKind::Synchronized(s) => body_can_break(&s.body),
        HirStmtKind::Defer(inner) => stmt_can_break(inner),
        // Statement-position expressions can carry a `Block` or
        // control-flow expression whose own stmts include a `Break`
        // (`let _ = { break; 0 };`). Recurse through control-flow
        // expression carriers.
        HirStmtKind::Expression(e) => expr_can_break(e),
        HirStmtKind::Return(Some(e)) => expr_can_break(e),
        HirStmtKind::VariableDecl(v) => v.init.as_ref().is_some_and(expr_can_break),
        // Nested loops swallow their own `break` — they can't reach
        // back out into us.
        HirStmtKind::While(_)
        | HirStmtKind::DoWhile(_)
        | HirStmtKind::ForLoop(_)
        | HirStmtKind::ForOf(_)
        | HirStmtKind::ForIn(_) => false,
        // Cannot reach a `break` that targets this loop. Enumerated
        // explicitly (no wildcard) so a new `HirStmtKind` forces a
        // decision here.
        HirStmtKind::Return(None)
        | HirStmtKind::Continue
        | HirStmtKind::Throw(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::Unset(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => false,
    }
}

/// True iff `expr` carries a control-flow shape (Block / If / Match /
/// Ternary) whose nested statements contain a `Break` reachable at the
/// enclosing loop's nesting level. Arithmetic / call / literal exprs
/// can't carry statements, so they return `false` unconditionally.
fn expr_can_break(expr: &axle_hir::HirExpr) -> bool {
    match &expr.kind {
        HirExprKind::Block(b) => body_can_break(b),
        HirExprKind::If(c) | HirExprKind::Ternary(c) => {
            expr_can_break(&c.then_expr) || expr_can_break(&c.else_expr)
        }
        HirExprKind::Match(m) => m
            .arms
            .iter()
            .any(|a| expr_can_break(&a.body) || a.guard.as_ref().is_some_and(expr_can_break)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{FunctionId, HirExpr, HirExprKind, HirFunction, HirIfStmt, HirNodeId, HirType};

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
