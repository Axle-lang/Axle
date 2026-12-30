//! The stores of one function body whose target holds an owning type, the
//! floor the decision table is closed against.
//!
//! # Pipeline role
//!
//! A store onto an owning target displaces a value: either a reclaim releases
//! it, hands it on, or declares it leaked, or nothing was decided and the value
//! is lost without a word. [`StoreSites`] names every such store, read from the
//! body before the walk rewrites it, so closing the table against them turns the
//! silent case into an internal error at the store.
//!
//! # Entry / exit invariants
//!
//! Entry: the body as `drop_insertion` receives it, after the first stores are
//! folded into their declarations. Exit: each assignment whose value type
//! `ReclaimableTypes::admits`, with its node and span. A store of a value type
//! no reclaim releases outright (a scalar, a `string`, a counted handle) is not
//! a site: its discipline is balance or none, decided elsewhere.

use axle_diagnostics::Span;
use axle_hir_core::ids::HirNodeId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use crate::hir_passes::memory::drop_insertion::bindings::reclaimable_ty::ReclaimableTypes;

/// One store onto an owning target.
#[derive(Clone, Copy, Debug)]
pub(in super::super) struct OwningStore {
    /// The assignment node, which is where its verdict is filed.
    pub(in super::super) node: HirNodeId,
    /// Where the diagnostic points.
    pub(in super::super) span: Span,
}

/// The stores of one body whose value is of an owning type.
#[derive(Debug, Default)]
pub(in super::super) struct StoreSites {
    sites: Vec<OwningStore>,
}

impl StoreSites {
    /// The stores `body` makes onto an owning target.
    pub(in super::super) fn of(body: &HirBlock, types: ReclaimableTypes<'_>) -> Self {
        let mut scan = StoreScan {
            types,
            found: Vec::new(),
        };
        scan.visit_block(body);
        Self { sites: scan.found }
    }

    /// The sites, in the order the body reaches them.
    pub(in super::super) fn iter(&self) -> impl Iterator<Item = &OwningStore> {
        self.sites.iter()
    }
}

/// Collects every assignment of an owning-typed value.
struct StoreScan<'a> {
    types: ReclaimableTypes<'a>,
    found: Vec<OwningStore>,
}

impl HirVisit for StoreScan<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(assign) = &expr.kind {
            if self.types.admits(&assign.value.ty) {
                self.found.push(OwningStore {
                    node: expr.id,
                    span: expr.span,
                });
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::tests;

    const NODE: &str = "class Node {
    pub v : i32;
    Node(v : i32) { self.v = v; }
}
";

    fn stores_in(source: &str, function: &str) -> usize {
        let program = tests::analyze_code_uninlined(&format!("{NODE}{source}"));
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .expect("the fixture declares the function");
        let none = HashSet::new();
        let types = ReclaimableTypes {
            value_destructors: &none,
            traits: &none,
            owning_enums: &none,
        };
        StoreSites::of(&f.body, types).iter().count()
    }

    #[test]
    fn test_store_sites_a_store_of_an_owned_object_is_a_site() {
        let stores = stores_in(
            "fn run() : i32 {
    var a : Node = new Node(1);
    a = new Node(2);
    return a.v;
}",
            "run",
        );
        assert_eq!(stores, 1);
    }

    #[test]
    fn test_store_sites_a_scalar_store_is_not_a_site() {
        let stores = stores_in(
            "fn run() : i32 {
    var n : i32 = 1;
    n = 2;
    return n;
}",
            "run",
        );
        assert_eq!(stores, 0);
    }

    #[test]
    fn test_store_sites_a_store_inside_a_loop_is_a_site() {
        let stores = stores_in(
            "fn run(c : i32) : i32 {
    var a : Node = new Node(1);
    var i : i32 = 0;
    while (i < c) {
        a = new Node(i);
        i = i + 1;
    }
    return a.v;
}",
            "run",
        );
        assert_eq!(stores, 1);
    }
}
