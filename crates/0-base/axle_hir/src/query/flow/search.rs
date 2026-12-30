//! The one short-circuiting subtree search: "is there a node here that…".
//!
//! Every boolean probe over a body is the same walk — stop at the first node
//! that answers yes, leave alone a subtree that cannot hold the answer — and
//! differs only in what a node is asked. The walk is written once here; a
//! probe states its question as a closure returning a [`Probe`].
//!
//! Entry: a node, or a block. Exit: whether the closure answered
//! [`Probe::Found`] anywhere the walk reached. A probe is read-only and total:
//! it never fails, and a closure that always answers [`Probe::Descend`] gets
//! `false` after one full walk.

use crate::expr::HirExpr;
use crate::stmt::{HirBlock, HirStmt};
use crate::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

/// What a search decides at one node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// This node answers the question: the search ends with `true`.
    Found,
    /// Neither this node nor anything under it can answer: do not descend.
    Skip,
    /// This node does not answer; look under it.
    Descend,
}

impl Probe {
    /// [`Probe::Found`] when `condition` holds, otherwise [`Probe::Descend`]: the
    /// answer of a probe that never prunes.
    pub fn found_when(condition: bool) -> Probe {
        match condition {
            true => Probe::Found,
            false => Probe::Descend,
        }
    }
}

/// The walk behind every `any_*` door below.
struct Search<OnStmt, OnExpr> {
    on_stmt: OnStmt,
    on_expr: OnExpr,
    found: bool,
}

impl<OnStmt, OnExpr> HirVisit for Search<OnStmt, OnExpr>
where
    OnStmt: FnMut(&HirStmt) -> Probe,
    OnExpr: FnMut(&HirExpr) -> Probe,
{
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.found {
            return;
        }
        match (self.on_stmt)(stmt) {
            Probe::Found => self.found = true,
            Probe::Skip => {}
            Probe::Descend => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        match (self.on_expr)(expr) {
            Probe::Found => self.found = true,
            Probe::Skip => {}
            Probe::Descend => walk_hir_expr(self, expr),
        }
    }
}

impl HirBlock {
    /// Whether `on_stmt` or `on_expr` answers [`Probe::Found`] on any statement or
    /// expression of this block, nested ones included.
    pub fn any_node(
        &self,
        on_stmt: impl FnMut(&HirStmt) -> Probe,
        on_expr: impl FnMut(&HirExpr) -> Probe,
    ) -> bool {
        let mut search = Search {
            on_stmt,
            on_expr,
            found: false,
        };
        search.visit_block(self);
        search.found
    }

    /// [`HirBlock::any_node`] asking only about expressions: every statement is
    /// walked through.
    pub fn any_expr(&self, on_expr: impl FnMut(&HirExpr) -> Probe) -> bool {
        self.any_node(|_| Probe::Descend, on_expr)
    }

    /// [`HirBlock::any_node`] asking only about statements: every expression is
    /// walked through, since a value block holds statements too.
    pub fn any_stmt(&self, on_stmt: impl FnMut(&HirStmt) -> Probe) -> bool {
        self.any_node(on_stmt, |_| Probe::Descend)
    }
}

impl HirStmt {
    /// Whether `on_stmt` or `on_expr` answers [`Probe::Found`] on this statement or
    /// anything under it.
    pub fn any_node(
        &self,
        on_stmt: impl FnMut(&HirStmt) -> Probe,
        on_expr: impl FnMut(&HirExpr) -> Probe,
    ) -> bool {
        let mut search = Search {
            on_stmt,
            on_expr,
            found: false,
        };
        search.visit_stmt(self);
        search.found
    }

    /// [`HirStmt::any_node`] asking only about expressions: every statement is
    /// walked through.
    pub fn any_expr(&self, on_expr: impl FnMut(&HirExpr) -> Probe) -> bool {
        self.any_node(|_| Probe::Descend, on_expr)
    }

    /// [`HirStmt::any_node`] asking only about statements: every expression is
    /// walked through, since a value block holds statements too.
    pub fn any_stmt(&self, on_stmt: impl FnMut(&HirStmt) -> Probe) -> bool {
        self.any_node(on_stmt, |_| Probe::Descend)
    }
}

impl HirExpr {
    /// Whether `on_stmt` or `on_expr` answers [`Probe::Found`] on this expression or
    /// anything under it.
    pub fn any_node(
        &self,
        on_stmt: impl FnMut(&HirStmt) -> Probe,
        on_expr: impl FnMut(&HirExpr) -> Probe,
    ) -> bool {
        let mut search = Search {
            on_stmt,
            on_expr,
            found: false,
        };
        search.visit_expr(self);
        search.found
    }

    /// [`HirExpr::any_node`] asking only about expressions: every statement is
    /// walked through.
    pub fn any_expr(&self, on_expr: impl FnMut(&HirExpr) -> Probe) -> bool {
        self.any_node(|_| Probe::Descend, on_expr)
    }

    /// [`HirExpr::any_node`] asking only about statements: every expression is
    /// walked through, since a value block holds statements too.
    pub fn any_stmt(&self, on_stmt: impl FnMut(&HirStmt) -> Probe) -> bool {
        self.any_node(on_stmt, |_| Probe::Descend)
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::HirExprKind;
    use crate::stmt::HirStmtKind;

    const TARGET: i128 = 7;

    /// What `wrapped(literal(TARGET))` shows a search before the hit: the block
    /// expression, then the literal.
    const NODES_ASKED_UP_TO_THE_HIT: usize = 2;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn literal(value: i128) -> HirExpr {
        expr(HirExprKind::IntLiteral(value))
    }

    /// A block expression holding one statement: the nesting a search must
    /// descend through.
    fn wrapped(inner: HirExpr) -> HirExpr {
        let block = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(inner), Span::dummy())],
            Span::dummy(),
        );
        expr(HirExprKind::Block(Box::new(block)))
    }

    fn is_target(e: &HirExpr) -> Probe {
        Probe::found_when(matches!(e.kind, HirExprKind::IntLiteral(TARGET)))
    }

    #[test]
    fn test_found_when_answers_found_or_descend_and_never_skip() {
        assert_eq!(Probe::found_when(true), Probe::Found);
        assert_eq!(Probe::found_when(false), Probe::Descend);
    }

    #[test]
    fn test_any_expr_finds_a_node_below_a_block() {
        assert!(wrapped(literal(TARGET)).any_expr(is_target));
    }

    #[test]
    fn test_any_expr_answers_false_when_no_node_matches() {
        assert!(!wrapped(literal(TARGET + 1)).any_expr(is_target));
    }

    #[test]
    fn test_any_expr_skip_hides_the_subtree_below_the_node() {
        let skip_blocks = |e: &HirExpr| match matches!(e.kind, HirExprKind::Block(_)) {
            true => Probe::Skip,
            false => is_target(e),
        };
        assert!(!wrapped(literal(TARGET)).any_expr(skip_blocks));
        assert!(literal(TARGET).any_expr(skip_blocks));
    }

    #[test]
    fn test_any_expr_stops_asking_after_the_first_found() {
        let mut asked = 0;
        let found = wrapped(literal(TARGET)).any_expr(|e| {
            asked += 1;
            is_target(e)
        });
        assert!(found);
        assert_eq!(asked, NODES_ASKED_UP_TO_THE_HIT);
    }

    #[test]
    fn test_any_node_asks_statements_and_skips_what_they_hold() {
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(literal(TARGET)),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        let skip_expression_statements =
            |s: &HirStmt| match matches!(s.kind, HirStmtKind::Expression(_)) {
                true => Probe::Skip,
                false => Probe::Descend,
            };
        assert!(!body.any_node(skip_expression_statements, is_target));
        assert!(body.any_expr(is_target));
    }

    #[test]
    fn test_any_node_found_on_a_statement_ends_the_search() {
        let local = expr(HirExprKind::Local(LocalId::new(0)));
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(local), Span::dummy())],
            Span::dummy(),
        );
        assert!(body.any_node(|_| Probe::Found, |_| Probe::Descend));
    }

    /// A value block holds statements, so a search for one walks through the
    /// expressions above it.
    #[test]
    fn test_any_stmt_finds_a_statement_inside_a_value_block() {
        let exit = HirStmt::new(HirStmtKind::Return(None), Span::dummy());
        let block = HirBlock::new(vec![exit], Span::dummy());
        let value = expr(HirExprKind::Block(Box::new(block)));
        let outer = HirStmt::new(HirStmtKind::Expression(value.clone()), Span::dummy());

        let is_return =
            |stmt: &HirStmt| Probe::found_when(matches!(stmt.kind, HirStmtKind::Return(_)));
        assert!(value.any_stmt(is_return));
        assert!(outer.any_stmt(is_return));
        assert!(!expr(HirExprKind::IntLiteral(TARGET)).any_stmt(is_return));
    }

    #[test]
    fn test_any_stmt_asks_the_statement_it_starts_from() {
        let exit = HirStmt::new(HirStmtKind::Break, Span::dummy());
        assert!(exit.any_stmt(|stmt| Probe::found_when(matches!(stmt.kind, HirStmtKind::Break))));
        assert!(!exit.any_stmt(|_| Probe::Skip));
    }
}
