//! Where a function's result comes from — every expression node whose value
//! can reach the caller.
//!
//! # Two carriers, and why that is the whole point of this module
//!
//! A function hands its value back through **two** unrelated HIR carriers:
//!
//! 1. `HirStmtKind::Return(Some(e))` — the explicit `return e;`, a statement;
//! 2. `HirBlock::result` on the **function body** — the implicit tail
//!    expression, which is not a statement at all and which no statement walk
//!    ever reaches.
//!
//! The second is not an exotic shape. `hir_builder::stmt::block` lifts *any*
//! trailing expression statement into `result`, because the AST carries no
//! "had a semicolon" flag, and `hir_analyses::tail_expr` then stamps
//! [`HirFunction::tail_expr_returns`] so codegen routes it into a real `ret`.
//! A body can therefore carry both carriers at once — an early `return` plus a
//! lifted tail — and a consumer that knows only about the first sees a
//! *proper subset* of the returns while believing it has them all.
//!
//! That subset is not a precision loss, it is a wrong fact: an analysis that
//! joins "every return" over the `return 0;` of
//!
//! ```text
//! fn pick(x : i64) : i64 {
//!     if (x < 0) { return 0; }
//!     x + 3;
//! }
//! ```
//!
//! concludes `pick` returns `[0, 0]`, and a caller indexing with it drops a
//! bounds check on an access that is out of bounds. So the enumeration lives
//! here, once, and every consumer asks rather than re-walking — the same
//! reason [`super::borrowed_return`] handles `body.result` explicitly instead
//! of trusting the statement walker.
//!
//! # Which way it errs
//!
//! Towards **listing too much**. [`tail_is_a_return`] asks only whether the
//! body has a trailing expression, not whether the declared return type makes
//! it a value — so a `void` function's discarded tail is listed. Every
//! consumer joins over the list, so an extra node can only widen the answer,
//! while a missing one narrows it to a claim the function does not honour.

use crate::program::HirFunction;
use crate::stmt::HirStmtKind;
use crate::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};
use crate::{HirNodeId, HirStmt};

/// `true` when `f`'s trailing expression carries the function's result.
///
/// Deliberately **not** read off the [`HirFunction::tail_expr_returns`] stamp:
/// that field is written by one analysis at one schedule position, and a
/// consumer running before it would read `false` on a body that does return
/// through its tail. The structural question — "is there a trailing
/// expression?" — is true from lowering onwards and needs nothing to have run.
#[must_use]
pub fn tail_is_a_return(f: &HirFunction) -> bool {
    f.body.result.is_some()
}

/// Every expression node whose value can become `f`'s result: each explicit
/// `return e;` value, plus the body's trailing expression when
/// [`tail_is_a_return`].
///
/// Order is body order, `return`s first then the tail; callers join over the
/// list, so the order is not load-bearing.
#[must_use]
pub fn return_value_nodes(f: &HirFunction) -> Vec<HirNodeId> {
    let mut out = explicit_return_nodes(f);
    if tail_is_a_return(f) {
        if let Some(tail) = f.body.result.as_ref() {
            out.push(tail.id);
        }
    }
    out
}

/// The node id of every explicit `return e;` value in `f`'s body, nested
/// statements included.
///
/// Split out from [`return_value_nodes`] so the tail carrier is added in one
/// visible place rather than inside a walker, where forgetting it is exactly
/// what reads as complete.
fn explicit_return_nodes(f: &HirFunction) -> Vec<HirNodeId> {
    struct W(Vec<HirNodeId>);
    impl HirVisit for W {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::Return(Some(e)) = &stmt.kind {
                self.0.push(e.id);
            }
            walk_hir_stmt(self, stmt);
        }
    }
    let mut w = W(Vec::new());
    walk_hir_block(&mut w, &f.body);
    w.0
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::{HirBlock, HirExpr, HirExprKind, HirIfStmt, HirType};

    fn expr(id: u32, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), HirType::I64, kind)
    }

    fn lit(id: u32, n: i128) -> HirExpr {
        expr(id, HirExprKind::IntLiteral(n))
    }

    fn ret(value: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Return(Some(value)), Span::dummy())
    }

    fn func(stmts: Vec<HirStmt>, tail: Option<HirExpr>) -> HirFunction {
        let mut body = HirBlock::new(stmts, Span::dummy());
        body.result = tail.map(Box::new);
        HirFunction {
            name: "f".into(),
            return_type: HirType::I64,
            effective_return_type: HirType::I64,
            body,
            ..Default::default()
        }
    }

    #[test]
    fn test_return_value_nodes_explicit_return_is_listed() {
        let f = func(vec![ret(lit(1, 7))], None);
        assert_eq!(f_nodes(&f), vec![1]);
    }

    /// The carrier the statement walker cannot see. A consumer that joins over
    /// this list to summarise the return value would otherwise claim the
    /// function returns nothing at all.
    #[test]
    fn test_return_value_nodes_bare_tail_expression_is_listed() {
        let f = func(Vec::new(), Some(lit(2, 7)));
        assert_eq!(f_nodes(&f), vec![2]);
    }

    /// The shape that made the omission a wrong fact rather than a missing
    /// one: an early `return` **and** a lifted tail. Listing only the first
    /// yields a summary the tail path does not honour, which is what dropped a
    /// bounds check on an out-of-bounds access.
    #[test]
    fn test_return_value_nodes_early_return_and_tail_are_both_listed() {
        let guarded = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: lit(10, 1),
                then_block: HirBlock::new(vec![ret(lit(1, 0))], Span::dummy()),
                else_arm: None,
            }),
            Span::dummy(),
        );
        let f = func(vec![guarded], Some(lit(2, 3)));
        let mut got = f_nodes(&f);
        got.sort_unstable();
        assert_eq!(
            got,
            vec![1, 2],
            "both carriers must be listed — a consumer joining over only the \
             explicit `return` concludes a bound the tail path breaks"
        );
    }

    /// A `return` nested under a loop / branch is still a return.
    #[test]
    fn test_return_value_nodes_descends_into_nested_statements() {
        let inner = HirBlock::new(vec![ret(lit(5, 1))], Span::dummy());
        let stmt = HirStmt::new(HirStmtKind::Block(inner), Span::dummy());
        let f = func(vec![stmt], None);
        assert_eq!(f_nodes(&f), vec![5]);
    }

    /// Error case (CONV-033): a body with neither carrier lists nothing, which
    /// is what makes "no returns to reason about" distinguishable from "one
    /// return I happened to find".
    #[test]
    fn test_return_value_nodes_body_with_no_return_lists_nothing() {
        let f = func(vec![HirStmt::new(HirStmtKind::Break, Span::dummy())], None);
        assert!(f_nodes(&f).is_empty());
        assert!(!tail_is_a_return(&f));
    }

    fn f_nodes(f: &HirFunction) -> Vec<u32> {
        return_value_nodes(f).into_iter().map(|n| n.0).collect()
    }
}
