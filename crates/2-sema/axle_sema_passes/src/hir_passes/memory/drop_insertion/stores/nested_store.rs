//! A store of an owned value written where a value is read becomes a statement
//! of its own.
//!
//! What a store displaces is released by a statement next to it, so the reclaims
//! read stores that are statements. `f(a = b)`, `a = b = new T()`, a loop test and
//! a `for` update hold a store with no statement around it. Each is rewritten in
//! place, which keeps the order of evaluation:
//!
//! | Written | Becomes |
//! |---|---|
//! | `f(a = b)` | `f({ a = b; a })` |
//! | `for (…; …; a = b)` | `for (…; …; { a = b; })` |
//!
//! The value is read back from the place it was stored in: a temporary would be a
//! second name for the storage.
//!
//! Entry: a body whose first stores are folded into their declarations. Exit: a
//! store of a type the reclaims release is a statement or the tail of a block.
//! The one exception is a store whose target cannot be spelled twice
//! (`HirExpr::store_read_back`); it is left as written, and closing the decision
//! table reports it.

use std::mem;

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::NodeIdAllocator;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisitMut};

use crate::hir_passes::memory::drop_insertion::bindings::reclaimable_ty::ReclaimableTypes;

/// Rewrites the nested stores of one body.
pub(in super::super) struct NestedStores<'a> {
    /// The types whose displaced value a reclaim releases.
    pub(in super::super) types: ReclaimableTypes<'a>,
    /// Mints the nodes that read a value back.
    pub(in super::super) ids: &'a mut NodeIdAllocator,
}

impl NestedStores<'_> {
    /// Make every nested store of `body` a statement.
    pub(in super::super) fn settle_in(mut self, body: &mut HirBlock) {
        self.visit_block(body);
    }

    /// `true` when the value `expr` stores is one a reclaim answers for.
    fn is_owned_store(&self, expr: &HirExpr) -> bool {
        let HirExprKind::Assign(store) = &expr.kind else {
            return false;
        };
        self.types.admits(&store.value.ty)
    }

    /// Settle the stores inside `expr` and leave `expr` itself alone, for a
    /// position the walk already reads as a statement.
    fn settle_inside(&mut self, expr: &mut HirExpr) {
        match matches!(expr.kind, HirExprKind::Assign(_)) {
            true => walk_hir_expr_mut(self, expr),
            false => self.visit_expr(expr),
        }
    }

    /// Settle an expression whose value nobody reads: the store it is, if it is
    /// one, becomes a block that yields nothing.
    fn settle_discarded(&mut self, expr: &mut HirExpr) {
        self.settle_inside(expr);
        if self.is_owned_store(expr) {
            self.wrap_store(expr, None);
        }
    }

    /// Replace the store `expr` by a block that runs it, then yields `value`.
    fn wrap_store(&mut self, expr: &mut HirExpr, value: Option<HirExpr>) {
        let id = self.ids.fresh();
        let span = expr.span;
        let ty = match &value {
            Some(read) => read.ty.clone(),
            None => HirType::Unit,
        };
        let store = mem::replace(expr, HirExpr::error(id, span, ty));
        let run = HirStmt::new(HirStmtKind::Expression(store), span);
        expr.kind = HirExprKind::Block(Box::new(HirBlock {
            stmts: vec![run],
            result: value.map(Box::new),
            span,
        }));
    }
}

impl HirVisitMut for NestedStores<'_> {
    fn visit_block(&mut self, block: &mut HirBlock) {
        for stmt in &mut block.stmts {
            self.visit_stmt(stmt);
        }
        if let Some(tail) = &mut block.result {
            self.settle_inside(tail);
        }
    }

    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::Expression(expr) = &mut stmt.kind {
            self.settle_inside(expr);
            return;
        }
        if let HirStmtKind::ForLoop(for_loop) = &mut stmt.kind {
            if let Some(update) = &mut for_loop.update {
                self.settle_discarded(update);
            }
        }
        walk_hir_stmt_mut(self, stmt);
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        if !self.is_owned_store(expr) {
            return;
        }
        if let Some(value) = expr.store_read_back(self.ids) {
            self.wrap_store(expr, Some(value));
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    use super::*;
    use crate::tests;

    const PRELUDE: &str = "class Node {
    pub v : i32;
    Node(v : i32) { self.v = v; }
}
class Holder {
    pub node : Node;
    Holder() { self.node = new Node(0); }
}
fn read(n : Node) : i32 { return n.v; }
fn made() : Holder { return new Holder(); }
";

    /// What became of the stores of a `Node` a body holds.
    #[derive(Debug, Default, PartialEq, Eq)]
    struct Settled {
        /// The blocks that run one and yield its value.
        yielding: usize,
        /// The blocks that run one and yield nothing.
        silent: usize,
        /// The stores left as written, which the decision table refuses.
        refused: usize,
    }

    impl HirVisit for Settled {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Block(block) = &expr.kind {
                if block.stmts.iter().any(stores_an_object) {
                    match block.result {
                        Some(_) => self.yielding += 1,
                        None => self.silent += 1,
                    }
                }
            }
            walk_hir_expr(self, expr);
        }
    }

    fn stores_an_object(stmt: &HirStmt) -> bool {
        let HirStmtKind::Expression(expr) = &stmt.kind else {
            return false;
        };
        let HirExprKind::Assign(store) = &expr.kind else {
            return false;
        };
        matches!(store.value.ty, HirType::HeapOwned(_))
    }

    /// Analyse a function whose body is `body` and count what the pass made.
    fn settled(body: &str) -> Settled {
        let source = format!("{PRELUDE}fn run() : i32 {{\n{body}\nreturn 0;\n}}");
        let (program, errors) = tests::analyze_code_recovering(&source);

        let mut settled = Settled {
            refused: errors.len(),
            ..Settled::default()
        };
        settled.visit_block(&tests::user_fn(&program, "run").body);
        settled
    }

    /// Exactly `yielding` stores wrapped with their value read back.
    fn yields(yielding: usize) -> Settled {
        Settled {
            yielding,
            ..Settled::default()
        }
    }

    #[test]
    fn test_nested_stores_an_argument_is_wrapped_and_read_back() {
        let body = "var a = new Node(1); read(a = new Node(2));";
        assert_eq!(settled(body), yields(1));
    }

    #[test]
    fn test_nested_stores_a_field_reached_by_names_is_read_back() {
        let body = "var h = new Holder(); read(h.node = new Node(2));";
        assert_eq!(settled(body), yields(1));
    }

    #[test]
    fn test_nested_stores_a_chain_wraps_every_link_but_the_statement() {
        let body = "var a = new Node(1); var b = new Node(2); var c = new Node(3);
a = b = c = new Node(4);";
        assert_eq!(settled(body), yields(2));
    }

    #[test]
    fn test_nested_stores_a_for_update_yields_nothing() {
        let body = "var a = new Node(1);
for (var i = 0; i < 2; a = new Node(i)) { i = i + 1; }";
        let expected = Settled {
            silent: 1,
            ..Settled::default()
        };
        assert_eq!(settled(body), expected);
    }

    #[test]
    fn test_nested_stores_a_for_test_is_wrapped_and_read_back() {
        let body = "var a = new Node(1);
for (var i = 0; (a = new Node(i)).v < 2; i = i + 1) { }";
        assert_eq!(settled(body), yields(1));
    }

    #[test]
    fn test_nested_stores_a_statement_and_a_block_tail_stay_as_written() {
        let body = "var a = new Node(1);
a = new Node(2);
if (true) { a = new Node(3); }";
        assert_eq!(settled(body), Settled::default());
    }

    #[test]
    fn test_nested_stores_a_scalar_store_stays_as_written() {
        let body = "var a = 1; var b = 2; a = b = 3;";
        assert_eq!(settled(body), Settled::default());
    }

    #[test]
    fn test_nested_stores_a_target_behind_a_call_is_left() {
        let body = "read(made().node = new Node(2));";
        let expected = Settled {
            refused: 1,
            ..Settled::default()
        };
        assert_eq!(settled(body), expected);
    }

    /// The inner store is settled; the outer one would be read back from
    /// another object.
    #[test]
    fn test_nested_stores_a_value_that_moves_its_own_target_is_left() {
        let body = "var h = new Holder(); var other = new Holder();
read(h.node = (h = other).node);";
        let expected = Settled {
            refused: 1,
            ..yields(1)
        };
        assert_eq!(settled(body), expected);
    }
}
