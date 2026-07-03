//! Fresh-id re-stamping for a cloned HIR subtree.
//!
//! When sema clones an expression subtree — a `RefcountInc` operand aliasing a
//! read, a `ReclaimSlot`'s `place` mirroring the store it precedes — the clone
//! must own a unique node-id range: program-wide node-id uniqueness underpins
//! codegen's per-node caches and the identity-keyed sema analyses. A duplicate
//! id would silently confuse them.

use crate::visitor::{walk_hir_expr_mut, HirVisitMut};
use crate::{HirExpr, NodeIdAllocator};

/// Re-stamp a fresh [`crate::HirNodeId`] on **every** node of `expr` (the node
/// itself and every descendant), minting from `ids`. Rides the exhaustive
/// `walk_hir_expr_mut` descent, so a new `HirExprKind` cannot silently escape
/// the refresh.
pub fn refresh_subtree_ids(expr: &mut HirExpr, ids: &mut NodeIdAllocator) {
    struct Refresh<'a> {
        ids: &'a mut NodeIdAllocator,
    }
    impl HirVisitMut for Refresh<'_> {
        fn visit_expr(&mut self, e: &mut HirExpr) {
            e.id = self.ids.fresh();
            walk_hir_expr_mut(self, e);
        }
    }
    Refresh { ids }.visit_expr(expr);
}
