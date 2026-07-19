//! Fresh-id re-stamping for a cloned HIR subtree.
//!
//! When sema clones an expression subtree — a `RefcountInc` operand aliasing a
//! read, a `ReclaimSlot`'s `place` mirroring the store it precedes — the clone
//! must own a unique node-id range: program-wide node-id uniqueness underpins
//! codegen's per-node caches and the identity-keyed sema analyses. A duplicate
//! id would silently confuse them.

use crate::visitor::{walk_hir_expr_mut, HirVisitMut};
use crate::{HirExpr, HirStmt, NodeIdAllocator};

/// The shared re-stamper: overrides only `visit_expr`, minting a fresh id
/// on every expression node and riding the exhaustive default descent for
/// statements / blocks / lvalues. A new `HirExprKind` cannot escape it.
struct Refresh<'a> {
    ids: &'a mut NodeIdAllocator,
}

impl HirVisitMut for Refresh<'_> {
    fn visit_expr(&mut self, e: &mut HirExpr) {
        e.id = self.ids.fresh();
        walk_hir_expr_mut(self, e);
    }
}

/// Re-stamp a fresh [`crate::HirNodeId`] on **every** node of `expr` (the node
/// itself and every descendant), minting from `ids`. Rides the exhaustive
/// `walk_hir_expr_mut` descent, so a new `HirExprKind` cannot silently escape
/// the refresh.
pub fn refresh_subtree_ids(expr: &mut HirExpr, ids: &mut NodeIdAllocator) {
    Refresh { ids }.visit_expr(expr);
}

/// Re-stamp a fresh [`crate::HirNodeId`] on every expression node reachable
/// from `stmt` (its sub-expressions and every nested block / statement),
/// minting from `ids`. The statement-cloning counterpart of
/// [`refresh_subtree_ids`], used when a whole statement subtree is spliced
/// into a new position (e.g. a constructor body inlined at an allocation
/// site) and must own a unique node-id range.
pub fn refresh_stmt_ids(stmt: &mut HirStmt, ids: &mut NodeIdAllocator) {
    Refresh { ids }.visit_stmt(stmt);
}
