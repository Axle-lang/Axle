//! Structural control-flow queries over the HIR.
//!
//! Pure, side-effect-free recursion over `HirBlock` / `HirStmt` — no
//! types, no naming, no allocation. Shared so the two consumers cannot
//! drift:
//!
//! - `axle_sema::hir_checks::flow::reachable_return` (E0009 missing
//!   return) calls [`block_terminates`] with `tail_is_exit = true`: a
//!   block's tail expression is the function's implicit return value, so
//!   it counts as termination.
//! - `axle_sema::hir_passes::drop_insertion` calls [`stmt_terminates`]
//!   with `tail_is_exit = false`: there a tail expression is a
//!   fall-through *value* the dec-hoist still has to run before, so it is
//!   **not** an exit; only a `return` / `throw` / divergent infinite loop
//!   means control never reaches the scope-exit dec append point.
//!
//! `break` / `continue` are intentionally **not** treated as termination
//! here: they leave the enclosing loop, not the function. A caller that
//! needs "leaves the current block" (drop-insertion's per-block dec gate)
//! ORs a bare-`break`/`continue` check on top of [`stmt_terminates`].

use crate::expr::{ControlFlowRef, HirExpr, HirExprKind};
use crate::stmt::{HirBlock, HirStmt, HirStmtKind};

/// `true` when every path through `block` leaves the function via
/// `return` / `throw` (or a divergent infinite loop). When `tail_is_exit`
/// the block's tail expression (`block.result`) counts as an implicit
/// return; otherwise it is a fall-through value (see the module doc).
pub fn block_terminates(block: &HirBlock, tail_is_exit: bool) -> bool {
    let tail = tail_is_exit && block.result.is_some();
    let stmts = &block.stmts;
    if stmts.is_empty() {
        return tail;
    }
    // Any top-level return / throw guarantees the block exits there.
    // Nested returns (inside `if` arms etc.) are handled recursively via
    // `stmt_terminates` on the last statement.
    if stmts
        .iter()
        .any(|s| matches!(s.kind, HirStmtKind::Return(_) | HirStmtKind::Throw(_)))
    {
        return true;
    }
    stmts
        .last()
        .is_some_and(|s| stmt_terminates(s, tail_is_exit))
        || tail
}

/// `true` when `stmt`'s every path leaves the function via `return` /
/// `throw` (or a divergent infinite loop). `tail_is_exit` is threaded
/// into nested blocks (see [`block_terminates`]).
pub fn stmt_terminates(stmt: &HirStmt, tail_is_exit: bool) -> bool {
    match &stmt.kind {
        HirStmtKind::Return(_) | HirStmtKind::Throw(_) => true,
        HirStmtKind::Block(b) => block_terminates(b, tail_is_exit),
        HirStmtKind::If(i) => {
            let then_ok = block_terminates(&i.then_block, tail_is_exit);
            let else_ok = match (&i.else_block, &i.else_if) {
                (Some(b), _) => block_terminates(b, tail_is_exit),
                (None, Some(ei)) => stmt_terminates(ei, tail_is_exit),
                (None, None) => false,
            };
            then_ok && else_ok
        }
        // `try { … } catch { … } finally { … }` terminates when the
        // try-block AND every catch arm terminate, or when a `finally`
        // that itself terminates runs last on every path.
        HirStmtKind::TryCatch(tc) => {
            tc.finally_block
                .as_ref()
                .is_some_and(|b| block_terminates(b, tail_is_exit))
                || (block_terminates(&tc.try_block, tail_is_exit)
                    && tc
                        .catches
                        .iter()
                        .all(|c| block_terminates(&c.body, tail_is_exit)))
        }
        // Transparent wrappers: terminate iff their body does.
        HirStmtKind::TryResources(tr) => block_terminates(&tr.body, tail_is_exit),
        HirStmtKind::Synchronized(s) => block_terminates(&s.body, tail_is_exit),
        // `while (true) { … }` / `do { … } while (true)` / C-style
        // `for (init; ; update)` with no break reachable from the body's
        // top level never falls through — divergence, not fall-through.
        HirStmtKind::While(w) => {
            matches!(w.condition.kind, HirExprKind::BoolLiteral(true)) && !body_can_break(&w.body)
        }
        HirStmtKind::DoWhile(dw) => {
            matches!(dw.condition.kind, HirExprKind::BoolLiteral(true)) && !body_can_break(&dw.body)
        }
        HirStmtKind::ForLoop(fl) => fl.condition.is_none() && !body_can_break(&fl.body),
        // None of these leave the function on their own. A loop with a
        // normal exit condition can fall through (`ForOf` and a
        // conditional `While` / `ForLoop`), and `Break` / `Continue` leave
        // the loop, not the function. Enumerated explicitly (no wildcard)
        // so a new `HirStmtKind` forces a decision here.
        HirStmtKind::Expression(_)
        | HirStmtKind::VariableDecl(_)
        | HirStmtKind::ForOf(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Defer(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
        | HirStmtKind::DropEnumPayload { .. }
        | HirStmtKind::DropArray { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => false,
    }
}

/// `true` when `block` contains a `break` that targets the enclosing loop
/// (a nested loop swallows its own `break`). Drives the infinite-loop
/// divergence arms of [`stmt_terminates`].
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
        // Statement-position expressions can carry a control-flow shape
        // whose own statements include a `Break` (`let _ = { break; 0 };`).
        HirStmtKind::Expression(e) => expr_can_break(e),
        HirStmtKind::Return(Some(e)) => expr_can_break(e),
        HirStmtKind::VariableDecl(v) => v.init.as_ref().is_some_and(expr_can_break),
        // Nested loops swallow their own `break`.
        HirStmtKind::While(_)
        | HirStmtKind::DoWhile(_)
        | HirStmtKind::ForLoop(_)
        | HirStmtKind::ForOf(_) => false,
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
        | HirStmtKind::DropOwnedObject { .. }
        | HirStmtKind::DropEnumPayload { .. }
        | HirStmtKind::DropArray { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => false,
    }
}

/// `true` when `expr` carries a control-flow shape whose nested
/// statements contain a `break` reachable at the enclosing loop's nesting
/// level.
///
/// Variant selection is routed through [`HirExpr::as_control_flow`] — the
/// single closed classifier of "control flow in value position" — and the
/// resulting [`ControlFlowRef`] is matched exhaustively (no wildcard). A
/// non-control-flow expression yields `None` and categorically cannot hold
/// a statement-level `break`, so it is `false`. This shares the classifier
/// with [`ControlFlowRef::for_each_branch`] (the escape/arena value-out
/// walk): adding a new control-flow variant breaks *both* matches at
/// compile time, so neither can silently regrow a blind spot (the gap
/// that previously dropped `NullCoalesce` from this walk).
///
/// The break-reachable positions are wider than the escape value-out set:
/// a `Block` descends into its statements (its tail is *not* a value-out
/// branch for escape, but a `break` can sit anywhere in its body), and a
/// `Match` arm's `guard` is searched as well as its `body`. These extra
/// positions are why this walk matches `ControlFlowRef` directly rather
/// than reusing `for_each_branch`.
fn expr_can_break(expr: &HirExpr) -> bool {
    let Some(cf) = expr.as_control_flow() else {
        return false;
    };
    match cf {
        ControlFlowRef::Block(b) => body_can_break(b),
        ControlFlowRef::Ternary(c) => expr_can_break(&c.then_expr) || expr_can_break(&c.else_expr),
        ControlFlowRef::Match(m) => m
            .arms
            .iter()
            .any(|a| expr_can_break(&a.body) || a.guard.as_ref().is_some_and(expr_can_break)),
        ControlFlowRef::NullCoalesce(nc) => expr_can_break(&nc.lhs) || expr_can_break(&nc.rhs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expr::{
        HirConditional, HirExpr, HirExprKind, HirMatch, HirMatchArm, HirNullCoalesce,
    };
    use crate::ids::HirNodeId;
    use crate::pattern::HirPattern;
    use crate::ty::HirType;
    use axle_diagnostics::Span;

    fn lit(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn wrap(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn break_stmt() -> HirStmt {
        HirStmt::new(HirStmtKind::Break, Span::dummy())
    }

    /// A block-expression whose body contains a `break` at top level.
    fn block_with_break() -> HirExpr {
        let block = HirBlock::new(vec![break_stmt()], Span::dummy());
        wrap(HirExprKind::Block(Box::new(block)))
    }

    fn conditional(then_e: HirExpr, else_e: HirExpr) -> HirConditional {
        HirConditional {
            cond: Box::new(lit(1)),
            then_expr: Box::new(then_e),
            else_expr: Box::new(else_e),
        }
    }

    #[test]
    fn test_expr_can_break_plain_literal_is_false() {
        assert!(!expr_can_break(&lit(0)));
    }

    #[test]
    fn test_expr_can_break_block_with_break_is_true() {
        assert!(expr_can_break(&block_with_break()));
    }

    #[test]
    fn test_expr_can_break_block_without_break_is_false() {
        let block = HirBlock::new(vec![], Span::dummy());
        assert!(!expr_can_break(&wrap(HirExprKind::Block(Box::new(block)))));
    }

    #[test]
    fn test_expr_can_break_ternary_then_branch_is_true() {
        let t = conditional(block_with_break(), lit(0));
        assert!(expr_can_break(&wrap(HirExprKind::Ternary(t))));
    }

    #[test]
    fn test_expr_can_break_ternary_else_branch_is_true() {
        let c = conditional(lit(0), block_with_break());
        assert!(expr_can_break(&wrap(HirExprKind::Ternary(c))));
    }

    #[test]
    fn test_expr_can_break_conditional_cond_only_is_false() {
        // The `cond` is evaluated unconditionally and is never reported as
        // a break-bearing branch — only `then` / `else` are searched.
        let c = HirConditional {
            cond: Box::new(block_with_break()),
            then_expr: Box::new(lit(0)),
            else_expr: Box::new(lit(0)),
        };
        assert!(!expr_can_break(&wrap(HirExprKind::Ternary(c))));
    }

    #[test]
    fn test_expr_can_break_match_arm_body_is_true() {
        let m = HirMatch {
            scrutinee: Box::new(lit(0)),
            arms: vec![HirMatchArm {
                pattern: HirPattern::Wildcard,
                guard: None,
                body: block_with_break(),
                span: Span::dummy(),
            }],
        };
        assert!(expr_can_break(&wrap(HirExprKind::Match(m))));
    }

    #[test]
    fn test_expr_can_break_match_arm_guard_is_true() {
        let m = HirMatch {
            scrutinee: Box::new(lit(0)),
            arms: vec![HirMatchArm {
                pattern: HirPattern::Wildcard,
                guard: Some(block_with_break()),
                body: lit(0),
                span: Span::dummy(),
            }],
        };
        assert!(expr_can_break(&wrap(HirExprKind::Match(m))));
    }

    // F-1 regression: a `break` inside either `??` operand must be seen.
    // Before the classifier unification, `NullCoalesce` fell through the
    // hand-rolled wildcard and this returned `false`.
    #[test]
    fn test_expr_can_break_null_coalesce_lhs_is_true() {
        let nc = HirNullCoalesce {
            lhs: Box::new(block_with_break()),
            rhs: Box::new(lit(0)),
        };
        assert!(expr_can_break(&wrap(HirExprKind::NullCoalesce(nc))));
    }

    #[test]
    fn test_expr_can_break_null_coalesce_rhs_is_true() {
        let nc = HirNullCoalesce {
            lhs: Box::new(lit(0)),
            rhs: Box::new(block_with_break()),
        };
        assert!(expr_can_break(&wrap(HirExprKind::NullCoalesce(nc))));
    }

    #[test]
    fn test_expr_can_break_null_coalesce_no_break_is_false() {
        let nc = HirNullCoalesce {
            lhs: Box::new(lit(1)),
            rhs: Box::new(lit(2)),
        };
        assert!(!expr_can_break(&wrap(HirExprKind::NullCoalesce(nc))));
    }

    // Integration through `body_can_break` — the bridge a `while (true)`
    // divergence check uses: a statement-position `??` carrying a `break`
    // in one operand must surface up the statement walk. This is the
    // observable consequence of F-1 one level above `expr_can_break`.
    #[test]
    fn test_body_can_break_through_null_coalesce_expression_stmt_is_true() {
        let nc = HirNullCoalesce {
            lhs: Box::new(block_with_break()),
            rhs: Box::new(lit(0)),
        };
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(wrap(HirExprKind::NullCoalesce(nc))),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        assert!(body_can_break(&body));
    }

    // Counterpart negative case: a statement-position `??` with no break in
    // either operand does not surface a break.
    #[test]
    fn test_body_can_break_through_null_coalesce_no_break_is_false() {
        let nc = HirNullCoalesce {
            lhs: Box::new(lit(1)),
            rhs: Box::new(lit(2)),
        };
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(wrap(HirExprKind::NullCoalesce(nc))),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        assert!(!body_can_break(&body));
    }
}
