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
//! second name for the storage. A place that cannot be spelled twice has the parts
//! in the way named first, in the order the store evaluates them:
//!
//! | Written | Becomes |
//! |---|---|
//! | `f(made().node = b)` | `f({ let t = made(); t.node = b; t.node })` |
//! | `f(xs[next()] = b)` | `f({ let i = next(); xs[i] = b; xs[i] })` |
//!
//! Entry: a body whose first stores are folded into their declarations. Exit: a
//! store of a type the reclaims release is a statement or the tail of a block.
//! The one exception is a store behind a raw pointer, or into a value nothing
//! holds (`HirExpr::store_target_parts`); it is left as written, and closing the
//! decision table reports it.

use std::mem;

use axle_common::Mutability;
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisitMut};

use crate::hir_passes::memory::drop_insertion::bindings::reclaimable_ty::ReclaimableTypes;
use crate::hir_passes::LocalMinter;

/// Rewrites the nested stores of one body.
pub(in super::super) struct NestedStores<'a> {
    /// The types whose displaced value a reclaim releases.
    pub(in super::super) types: ReclaimableTypes<'a>,
    /// Mints the nodes that read a value back.
    ids: &'a mut NodeIdAllocator,
    /// Mints the names that hold the parts of a place.
    minter: LocalMinter,
}

impl<'a> NestedStores<'a> {
    /// Make every nested store of `f` a statement.
    pub(in super::super) fn settle_in(
        f: &mut HirFunction,
        types: ReclaimableTypes<'a>,
        ids: &'a mut NodeIdAllocator,
    ) {
        let mut stores = Self {
            types,
            ids,
            minter: LocalMinter::for_function(f),
        };
        stores.visit_block(&mut f.body);
        stores.minter.commit_to(f);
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
            self.wrap_store(expr, Vec::new(), None);
        }
    }

    /// Name the parts of the place `store` writes that a second spelling of it
    /// would run again or find moved: one declaration each, in evaluation order.
    /// `None` leaves the store as it is.
    fn name_target_parts(&mut self, store: &mut HirExpr) -> Option<Vec<HirStmt>> {
        let parts = store.store_target_parts()?;
        Some(parts.into_iter().map(|part| self.name_part(part)).collect())
    }

    /// Read `part` through a new local, and return the declaration that fills it.
    fn name_part(&mut self, part: &mut HirExpr) -> HirStmt {
        let (span, ty) = (part.span, part.ty.clone());
        let local = self
            .minter
            .fresh(naming::store_target_name, ty.clone(), span);
        let read = HirExpr::new(
            self.ids.fresh(),
            span,
            ty.clone(),
            HirExprKind::Local(local),
        );
        let decl = HirVariableDecl {
            local,
            name: naming::store_target_name(local),
            ty,
            init: Some(mem::replace(part, read)),
            mutability: Mutability::Immutable,
        };
        HirStmt::new(HirStmtKind::VariableDecl(decl), span)
    }

    /// Replace the store `expr` by a block that runs `named`, then the store, then
    /// yields `value`.
    fn wrap_store(&mut self, expr: &mut HirExpr, mut named: Vec<HirStmt>, value: Option<HirExpr>) {
        let id = self.ids.fresh();
        let span = expr.span;
        let ty = match &value {
            Some(read) => read.ty.clone(),
            None => HirType::Unit,
        };
        let store = mem::replace(expr, HirExpr::error(id, span, ty));
        named.push(HirStmt::new(HirStmtKind::Expression(store), span));
        expr.kind = HirExprKind::Block(Box::new(HirBlock {
            stmts: named,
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
            return self.wrap_store(expr, Vec::new(), Some(value));
        }
        // Named on a copy: a place that still cannot be read back stays as written.
        let mut store = expr.clone();
        let Some(named) = self.name_target_parts(&mut store) else {
            return;
        };
        if let Some(value) = store.store_read_back(self.ids) {
            *expr = store;
            self.wrap_store(expr, named, Some(value));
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
struct Row { pub node : Node; }
class Table {
    pub row : Row;
    Table() { self.row = Row { node: new Node(0) }; }
}
fn copied(n : Node) : Node { return new Node(n.v); }
fn next() : i32 { return 0; }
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
        /// The diagnostics of the whole program. A store left as written is one: the
        /// decision table refuses it.
        diagnostics: usize,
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
            diagnostics: errors.len(),
            ..Settled::default()
        };
        settled.visit_block(&tests::user_fn(&program, "run").body);
        settled
    }

    /// The part of a place a name was given to.
    #[derive(Debug, PartialEq, Eq)]
    enum NamedPart {
        /// What the place is reached through.
        Object,
        Index,
        Other,
    }

    impl NamedPart {
        fn of(ty: &HirType) -> Self {
            match ty {
                HirType::HeapOwned(_) => Self::Object,
                HirType::I32 => Self::Index,
                _ => Self::Other,
            }
        }
    }

    /// The parts the pass gave a name, in the order it met them.
    fn names_given_in(body: &str) -> Vec<NamedPart> {
        let source = format!("{PRELUDE}fn run() : i32 {{\n{body}\nreturn 0;\n}}");
        let program = tests::analyze_code_uninlined(&source);
        tests::user_fn(&program, "run")
            .locals
            .iter()
            .filter(|local| local.name == naming::store_target_name(local.id))
            .map(|local| NamedPart::of(&local.ty))
            .collect()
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
    fn test_nested_stores_a_while_test_is_wrapped_and_read_back() {
        let body = "var a = new Node(1); var i = 0;
while ((a = new Node(i)).v < 2) { i = i + 1; }";
        assert_eq!(settled(body), yields(1));
    }

    #[test]
    fn test_nested_stores_a_returned_value_is_wrapped_and_read_back() {
        let body = "var a = new Node(1); if (true) { return read(a = new Node(2)); }";
        assert_eq!(settled(body), yields(1));
    }

    #[test]
    fn test_nested_stores_a_constant_index_gets_no_name() {
        let body = "let xs = new Node[2]; read(xs[0] = new Node(2));";
        assert_eq!(settled(body), yields(1));
        assert!(names_given_in(body).is_empty());
    }

    #[test]
    fn test_nested_stores_a_store_in_a_try_is_wrapped_and_read_back() {
        let body = "var a = new Node(1);
try { read(a = new Node(2)); } catch e : Exception { read(a); }";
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

    /// The object a call hands back is named, so the call runs once.
    #[test]
    fn test_nested_stores_a_target_behind_a_call_is_named_then_read_back() {
        assert_eq!(settled("read(made().node = new Node(2));"), yields(1));
    }

    /// The table is named, not the row: a row is a value, and a store into a copy
    /// of it would be lost.
    #[test]
    fn test_nested_stores_a_field_of_a_struct_names_the_object_that_holds_it() {
        let body = "var t = new Table(); read(t.row.node = copied((t = new Table()).row.node));";
        assert_eq!(settled(body), yields(2));
        assert_eq!(names_given_in(body), [NamedPart::Object]);
    }

    /// The index runs a call, so it is named; the array is a name already.
    #[test]
    fn test_nested_stores_a_computed_index_is_named_then_read_back() {
        let body = "let xs = new Node[2]; read(xs[next()] = new Node(2));";
        assert_eq!(settled(body), yields(1));
        assert_eq!(names_given_in(body), [NamedPart::Index]);
    }

    /// A `T[N]` and the rows in it are values: only the index is named.
    #[test]
    fn test_nested_stores_a_field_of_a_row_at_a_computed_index_names_the_index() {
        let body = "var rows = [Row { node: new Node(1) }];
read(rows[next()].node = new Node(2));";
        assert_eq!(settled(body), yields(1));
        assert_eq!(names_given_in(body), [NamedPart::Index]);
    }

    /// The store writes the object `h` named before its value moved `h`.
    #[test]
    fn test_nested_stores_a_value_that_moves_its_own_target_reads_the_first_object() {
        let body = "var h = new Holder(); var other = new Holder();
read(h.node = copied((h = other).node));";
        assert_eq!(settled(body), yields(2));
        assert_eq!(names_given_in(body), [NamedPart::Object]);
    }

    /// The value moves the index of the row, so the first index is named.
    #[test]
    fn test_nested_stores_a_value_that_moves_the_index_of_a_row_names_the_index() {
        let body = "var rows = [Row { node: new Node(1) }, Row { node: new Node(2) }]; var i = 0;
read(rows[i].node = new Node(i = 1));";
        assert_eq!(settled(body), yields(1));
        assert_eq!(names_given_in(body), [NamedPart::Index]);
    }

    /// A place already reached through names is given none.
    #[test]
    fn test_nested_stores_a_place_reached_by_names_gets_no_other_name() {
        let body = "var h = new Holder(); read(h.node = new Node(2));";
        assert!(names_given_in(body).is_empty());
    }
}
