//! Fresh-id re-stamping for a cloned HIR subtree.
//!
//! When sema clones an expression subtree — a `RefcountInc` operand aliasing a
//! read, a `ReclaimSlot`'s `place` mirroring the store it precedes — the clone
//! must own a unique node-id range: program-wide node-id uniqueness underpins
//! codegen's per-node caches and the identity-keyed sema analyses. A duplicate
//! id would silently confuse them.
//!
//! Re-stamping is what keeps the clone's ids unique, and is also what
//! disconnects it from every fact already stamped about the original: the
//! clone's nodes are keys in none of the `HirNodeId`-keyed tables on
//! `HirProgram`. The `_mapped` entry points return the [`NodeIdRemap`] that
//! reconnects them — use those when the caller intends to carry a stamped
//! fact across, and the plain ones when the clone is meant to start unstamped
//! (the conservative direction: an absent entry costs an optimisation, never
//! a bound).

use std::collections::HashMap;

use axle_hir_core::ids::HirNodeId;

use crate::expr::HirExpr;
use crate::program::NodeIdAllocator;
use crate::stmt::{HirBlock, HirStmt};
use crate::visitor::{walk_hir_expr_mut, HirVisitMut};

/// `original id → fresh id` for every node a refresh re-stamped — the bridge
/// back to the `HirNodeId`-keyed tables (`nonneg_values`, `discharged_faults`,
/// …), whose entries name the original's nodes and reach none of the clone's.
///
/// The map is exactly as unambiguous as the source tree's own ids: if two
/// source nodes already share an id, the last one visited owns the entry.
pub type NodeIdRemap = HashMap<HirNodeId, HirNodeId>;

/// The shared re-stamper: overrides only `visit_expr`, minting a fresh id
/// on every expression node and riding the exhaustive default descent for
/// statements / blocks / lvalues. A new `HirExprKind` cannot escape it.
struct Refresh<'a> {
    ids: &'a mut NodeIdAllocator,
    remap: NodeIdRemap,
}

impl HirVisitMut for Refresh<'_> {
    fn visit_expr(&mut self, e: &mut HirExpr) {
        let fresh = self.ids.fresh();
        self.remap.insert(e.id, fresh);
        e.id = fresh;
        walk_hir_expr_mut(self, e);
    }
}

impl<'a> Refresh<'a> {
    fn new(ids: &'a mut NodeIdAllocator) -> Self {
        Self {
            ids,
            remap: NodeIdRemap::new(),
        }
    }
}

/// Re-stamp a fresh [`HirNodeId`] on **every** node of `expr` (the node
/// itself and every descendant), minting from `ids`, and return the
/// `original → fresh` [`NodeIdRemap`]. Rides the exhaustive
/// `walk_hir_expr_mut` descent, so a new `HirExprKind` cannot silently escape
/// the refresh.
///
/// The mapped form to reach for when the caller must carry the original's
/// stamped facts onto the clone; [`refresh_subtree_ids`] is the same walk for
/// a caller that wants the clone unstamped.
pub fn refresh_subtree_ids_mapped(expr: &mut HirExpr, ids: &mut NodeIdAllocator) -> NodeIdRemap {
    let mut refresh = Refresh::new(ids);
    refresh.visit_expr(expr);
    refresh.remap
}

/// Re-stamp a fresh [`HirNodeId`] on **every** node of `expr`, minting from
/// `ids`. The clone lands unstamped in every id-keyed table; use
/// [`refresh_subtree_ids_mapped`] when a fact must follow it.
pub fn refresh_subtree_ids(expr: &mut HirExpr, ids: &mut NodeIdAllocator) {
    refresh_subtree_ids_mapped(expr, ids);
}

/// Re-stamp a fresh [`HirNodeId`] on every expression node reachable from
/// `stmt` (its sub-expressions and every nested block / statement), minting
/// from `ids`, and return the `original → fresh` [`NodeIdRemap`]. The
/// statement-cloning counterpart of [`refresh_subtree_ids_mapped`], used when
/// a whole statement subtree is spliced into a new position (e.g. a
/// constructor body inlined at an allocation site) and must own a unique
/// node-id range.
pub fn refresh_stmt_ids_mapped(stmt: &mut HirStmt, ids: &mut NodeIdAllocator) -> NodeIdRemap {
    let mut refresh = Refresh::new(ids);
    refresh.visit_stmt(stmt);
    refresh.remap
}

/// Re-stamp a fresh [`HirNodeId`] on every expression node reachable from
/// `stmt`. The spliced statement lands unstamped in every id-keyed table; use
/// [`refresh_stmt_ids_mapped`] when a fact must follow it.
pub fn refresh_stmt_ids(stmt: &mut HirStmt, ids: &mut NodeIdAllocator) {
    refresh_stmt_ids_mapped(stmt, ids);
}

/// Re-stamp a fresh [`HirNodeId`] on every expression node reachable from
/// `block`, minting from `ids`.
///
/// The whole-body counterpart of [`refresh_stmt_ids`], for a caller that clones a
/// **function body** rather than a statement — a generic method instantiated per
/// concrete argument list, where every instance would otherwise carry the
/// template's own ids and therefore collide with the template and with every
/// sibling instance.
/// The clone lands unstamped in every id-keyed table; use
/// [`refresh_block_ids_mapped`] when a fact must follow it.
pub fn refresh_block_ids(block: &mut HirBlock, ids: &mut NodeIdAllocator) {
    refresh_block_ids_mapped(block, ids);
}

/// [`refresh_block_ids`], handing back the `original → fresh` [`NodeIdRemap`]
/// for a caller that stamped facts on the block before renewing its ids.
pub fn refresh_block_ids_mapped(block: &mut HirBlock, ids: &mut NodeIdAllocator) -> NodeIdRemap {
    let mut refresh = Refresh::new(ids);
    refresh.visit_block(block);
    refresh.remap
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use super::*;
    use crate::expr::{HirArithBinary, HirExprKind};
    use crate::stmt::{HirBlock, HirStmtKind};
    use crate::visitor::{walk_hir_expr, HirVisit};

    fn literal(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(i128::from(id)),
        )
    }

    fn sum(id: u32, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I64,
                exactness: Default::default(),
            }),
        )
    }

    /// Every id present in the tree, in descent order.
    fn ids_of(expr: &HirExpr) -> Vec<HirNodeId> {
        #[derive(Default)]
        struct Collect(Vec<HirNodeId>);
        impl HirVisit for Collect {
            fn visit_expr(&mut self, e: &HirExpr) {
                self.0.push(e.id);
                walk_hir_expr(self, e);
            }
        }
        let mut c = Collect::default();
        c.visit_expr(expr);
        c.0
    }

    /// `(1 + 2) + 3` — two levels deep, so a refresh that stopped at the root
    /// or at the first level leaves a stale id behind for the map to miss.
    fn nested() -> HirExpr {
        sum(30, sum(20, literal(1), literal(2)), literal(3))
    }

    #[test]
    fn test_refresh_subtree_ids_mapped_covers_every_nested_node() {
        let mut expr = nested();
        let before = ids_of(&expr);
        let mut ids = NodeIdAllocator::new(100);
        let remap = refresh_subtree_ids_mapped(&mut expr, &mut ids);
        let after = ids_of(&expr);

        assert_eq!(before.len(), 5, "root, inner sum, and three leaves");
        assert!(
            after.iter().all(|id| *id >= HirNodeId::new(100)),
            "every node was re-stamped from the allocator, not just the root"
        );
        assert_eq!(remap.len(), before.len(), "one entry per node");
        for (old, new) in before.iter().zip(after.iter()) {
            assert_eq!(
                remap.get(old),
                Some(new),
                "the map sends each node's original id to the id it now carries"
            );
        }
        assert_eq!(ids.high_water(), 105, "five nodes minted, none skipped");
    }

    #[test]
    fn test_refresh_stmt_ids_mapped_covers_a_nested_block() {
        // `{ 1 + 2 + 3; }` as a statement, so the walk has to descend through
        // the block and its statement to reach the expression tree.
        let inner = HirStmt::new(HirStmtKind::Expression(nested()), Span::dummy());
        let block = HirBlock::new(vec![inner], Span::dummy());
        let mut stmt = HirStmt::new(HirStmtKind::Block(block), Span::dummy());

        let mut ids = NodeIdAllocator::new(200);
        let remap = refresh_stmt_ids_mapped(&mut stmt, &mut ids);
        assert_eq!(remap.len(), 5, "every expression under the nested block");
        assert_eq!(ids.high_water(), 205);
    }

    /// A copied block numbers its statements and its result: a copy sharing an id
    /// with the original would share the facts filed under it.
    #[test]
    fn test_refresh_block_ids_mapped_covers_the_statements_and_the_result() {
        let inner = HirStmt::new(HirStmtKind::Expression(nested()), Span::dummy());
        let mut block = HirBlock::new(vec![inner], Span::dummy());
        block.result = Some(Box::new(literal(9)));

        let mut ids = NodeIdAllocator::new(500);
        let remap = refresh_block_ids_mapped(&mut block, &mut ids);
        assert_eq!(remap.len(), 6, "five nodes in the statement, one result");
        assert_eq!(ids.high_water(), 506);
    }

    /// A source tree that already violates uniqueness cannot be repaired by
    /// the map: two nodes sharing one original id collapse to a single entry,
    /// and the entry names the last node visited. Callers remapping a table
    /// through it inherit that ambiguity — the reason the invariant is
    /// checked upstream rather than papered over here.
    #[test]
    fn test_refresh_subtree_ids_mapped_collapses_a_duplicated_source_id() {
        let mut expr = sum(5, literal(7), literal(7));
        let mut ids = NodeIdAllocator::new(400);
        let remap = refresh_subtree_ids_mapped(&mut expr, &mut ids);
        assert_eq!(
            remap.len(),
            2,
            "three nodes, two distinct source ids — the duplicate keeps one entry"
        );
        assert_eq!(
            ids.high_water(),
            403,
            "all three nodes were still re-stamped"
        );
    }

    /// The unmapped entry points are the same walk: they must re-stamp
    /// identically, only discarding the map.
    #[test]
    fn test_refresh_subtree_ids_restamps_like_the_mapped_form() {
        let (mut plain, mut mapped) = (nested(), nested());
        let mut plain_ids = NodeIdAllocator::new(300);
        let mut mapped_ids = NodeIdAllocator::new(300);
        refresh_subtree_ids(&mut plain, &mut plain_ids);
        refresh_subtree_ids_mapped(&mut mapped, &mut mapped_ids);
        assert_eq!(ids_of(&plain), ids_of(&mapped));
        assert_eq!(plain_ids.high_water(), mapped_ids.high_water());
    }
}
