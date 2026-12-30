//! `NodeBuilder` — the shared fresh-HIR-node maker.
//!
//! Any carrier that owns a [`NodeIdAllocator`] (a sema lowering context, a
//! post-lowering transform) mints expressions by repeating
//! `HirExpr::new(self.ids.fresh(), span, ty, kind)` at every site. This
//! extension trait replaces that with one shared [`Self::build_expr`] /
//! [`Self::build_error`]: implement the single [`Self::node_ids`] accessor
//! and the makers come for free, so a dropped `fresh()` can't leave a node
//! with a stale id.
//!
//! Lives in `axle_hir` (L1) rather than in a back-end: it is a pure
//! HIR-construction helper, usable by any HIR producer (sema's lowering and its transforms).
//!
//! `HirStmt` carries no node id (`HirStmt::new(kind, span)` needs no
//! allocator), so statement construction stays a plain call — there is
//! nothing to centralise there.

use axle_diagnostics::Span;
use axle_hir_core::ops::UnaryOp;
use axle_hir_core::stamp::Stamped;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{
    AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness, InlineSlots, SlotContent,
};

use super::id_refresh::refresh_subtree_ids;
use crate::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirIndexExpr, HirUnaryExpr};
use crate::program::NodeIdAllocator;
use crate::stmt::{HirBlock, HirStmt, HirStmtKind};

/// Mint fresh HIR expression nodes from a carrier that owns the id
/// allocator. Implementors supply only [`Self::node_ids`]; the maker
/// methods are shared defaults.
pub trait NodeBuilder {
    /// The carrier's node-id allocator — the single source of fresh ids.
    fn node_ids(&mut self) -> &mut NodeIdAllocator;

    /// A fresh expression node: `HirExpr::new(fresh_id, span, ty, kind)`.
    fn build_expr(&mut self, span: Span, ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(self.node_ids().fresh(), span, ty, kind)
    }

    /// `!operand`, at `span`.
    fn build_not(&mut self, span: Span, operand: HirExpr) -> HirExpr {
        self.build_expr(
            span,
            HirType::Bool,
            HirExprKind::Unary(HirUnaryExpr {
                exactness: Default::default(),
                op: UnaryOp::LogicalNot,
                operand: Box::new(operand),
            }),
        )
    }

    /// A fresh error-recovery node carrying a real span and type but the
    /// `HirExprKind::Error` payload — the maker the lowering context uses
    /// when a sub-expression failed to lower but analysis must continue.
    fn build_error(&mut self, span: Span, ty: HirType) -> HirExpr {
        HirExpr::error(self.node_ids().fresh(), span, ty)
    }

    /// One statement releasing every slot of `array`, the first slot first:
    /// `{ ReclaimSlot(array[0]); ReclaimSlot(array[1]); … }`.
    ///
    /// A slot holding a row gives the block of its own slots, `array[0][0]` first.
    /// `array` is read once per slot, so it names a place and calls nothing.
    fn build_slot_releases(&mut self, array: &HirExpr, slots: &InlineSlots, span: Span) -> HirStmt {
        let releases = (0..slots.count)
            .map(|slot| {
                let place = self.build_slot_read(array, slots, slot, span);
                match &slots.content {
                    SlotContent::Row(row) => self.build_slot_releases(&place, row, span),
                    SlotContent::Value(release) => {
                        let cleanup = release.clone();
                        HirStmt::new(HirStmtKind::ReclaimSlot { place, cleanup }, span)
                    }
                }
            })
            .collect();
        let block = HirExprKind::Block(Box::new(HirBlock::new(releases, span)));
        let teardown = self.build_expr(span, HirType::Unit, block);
        HirStmt::new(HirStmtKind::Expression(teardown), span)
    }

    /// `array[slot]`, a slot `slots` lays out, over a copy of `array`.
    fn build_slot_read(
        &mut self,
        array: &HirExpr,
        slots: &InlineSlots,
        slot: u64,
        span: Span,
    ) -> HirExpr {
        let mut receiver = array.clone();
        refresh_subtree_ids(&mut receiver, self.node_ids());
        let idx = HirExprKind::IntLiteral(i128::from(slot));
        let read = HirIndexExpr {
            receiver: Box::new(receiver),
            idx: Box::new(self.build_expr(span, HirType::I64, idx)),
            idx_signedness: IndexSignedness::KnownNonNeg,
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source: HirLenSource::Const(slots.count),
            bytes: AccessBytes::default(),
        };
        self.build_expr(span, slots.element.clone(), HirExprKind::Index(read))
    }

    /// A fresh `Call` expression carrying the shared shape every call lowering
    /// builds: the resolved `target`, its `args`, and the `callee_span` — the
    /// span of just the callee reference, often distinct from the whole-call
    /// `span`, kept for LSP colouring and later escape / diagnostic reasoning.
    /// The per-call-site `CallEffect` is stamped later by
    /// `hir_analyses::call_effects`, so it is `Default` at construction.
    fn build_call(
        &mut self,
        span: Span,
        ty: HirType,
        target: HirCallTarget,
        args: Vec<HirExpr>,
        callee_span: Span,
    ) -> HirExpr {
        self.build_expr(
            span,
            ty,
            HirExprKind::Call(HirCallExpr {
                target,
                args,
                callee_span,
                effect: Default::default(),
            }),
        )
    }
}

/// The allocator builds nodes itself where no carrier wraps it.
impl NodeBuilder for NodeIdAllocator {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
    use axle_hir_core::ty::ArraySize;
    use axle_hir_core::verdict::ArrayElementCleanup;

    use crate::visitor::{walk_hir_expr, HirVisit};

    use super::*;

    struct Carrier {
        ids: NodeIdAllocator,
    }
    impl NodeBuilder for Carrier {
        fn node_ids(&mut self) -> &mut NodeIdAllocator {
            &mut self.ids
        }
    }

    #[test]
    fn test_build_expr_mints_fresh_increasing_ids() {
        let mut c = Carrier {
            ids: NodeIdAllocator::new(10),
        };
        let a = c.build_expr(Span::dummy(), HirType::Unit, HirExprKind::SelfExpr);
        let b = c.build_expr(Span::dummy(), HirType::Unit, HirExprKind::SelfExpr);
        assert_eq!(a.id, HirNodeId::new(10));
        assert_eq!(b.id, HirNodeId::new(11));
        assert_ne!(a.id, b.id, "each build_expr must mint a distinct id");
    }

    #[test]
    fn test_build_not_negates_its_operand_under_a_fresh_id() {
        let mut c = Carrier {
            ids: NodeIdAllocator::new(3),
        };
        let flag = c.build_expr(Span::dummy(), HirType::Bool, HirExprKind::BoolLiteral(true));
        let negated = c.build_not(Span::dummy(), flag);
        assert_eq!(
            (negated.id, &negated.ty),
            (HirNodeId::new(4), &HirType::Bool)
        );
        let HirExprKind::Unary(not) = &negated.kind else {
            panic!("a negation is a unary node: {:?}", negated.kind);
        };
        assert_eq!(not.op, UnaryOp::LogicalNot);
        assert_eq!(not.operand.id, HirNodeId::new(3));
    }

    /// Every node of a subtree, by id.
    #[derive(Default)]
    struct Ids {
        seen: Vec<HirNodeId>,
    }

    impl HirVisit for Ids {
        fn visit_expr(&mut self, expr: &HirExpr) {
            self.seen.push(expr.id);
            walk_hir_expr(self, expr);
        }
    }

    /// The constant index of the slot `stmt` releases.
    fn released_slot(stmt: &HirStmt) -> Option<i128> {
        let HirStmtKind::ReclaimSlot { place, .. } = &stmt.kind else {
            return None;
        };
        let HirExprKind::Index(slot) = &place.kind else {
            return None;
        };
        slot.idx.as_int_literal()
    }

    /// The block of releases `teardown` is.
    fn block_of(teardown: &HirStmt) -> &HirBlock {
        let HirStmtKind::Expression(HirExpr {
            kind: HirExprKind::Block(block),
            ..
        }) = &teardown.kind
        else {
            panic!("the releases sit in one block: {teardown:?}");
        };
        block
    }

    #[test]
    fn test_build_slot_releases_releases_each_slot_once_under_its_own_nodes() {
        const SLOTS: u64 = 3;
        let object = HirType::heap_owned_class(TypeId::new(1));
        let slots = InlineSlots {
            element: object.clone(),
            count: SLOTS,
            content: SlotContent::Value(ArrayElementCleanup::DtorThenFree(TypeId::new(1))),
        };
        let array_ty = HirType::Array {
            elem: Box::new(object),
            size: ArraySize::Static(SLOTS),
        };
        let mut ids = NodeIdAllocator::new(0);
        let array = ids.build_expr(Span::dummy(), array_ty, HirExprKind::Local(LocalId::new(4)));

        let teardown = ids.build_slot_releases(&array, &slots, Span::dummy());

        let released: Vec<Option<i128>> = block_of(&teardown)
            .stmts
            .iter()
            .map(released_slot)
            .collect();
        assert_eq!(released, [Some(0), Some(1), Some(2)]);

        let mut nodes = Ids::default();
        nodes.visit_stmt(&teardown);
        let distinct: HashSet<HirNodeId> = nodes.seen.iter().copied().collect();
        assert_eq!(distinct.len(), nodes.seen.len(), "a node id is minted once");
        assert!(!distinct.contains(&array.id), "the array read is a copy");
    }

    /// The indices that reach the slot a `ReclaimSlot` releases, outermost first.
    fn way_to_slot(stmt: &HirStmt) -> Vec<i128> {
        let HirStmtKind::ReclaimSlot { place, .. } = &stmt.kind else {
            return Vec::new();
        };
        let mut way = Vec::new();
        let mut at = place;
        while let HirExprKind::Index(slot) = &at.kind {
            way.extend(slot.idx.as_int_literal());
            at = &slot.receiver;
        }
        way.reverse();
        way
    }

    #[test]
    fn test_build_slot_releases_of_rows_releases_the_slots_of_each_row_in_order() {
        const SLOTS: u64 = 2;
        let object = HirType::heap_owned_class(TypeId::new(1));
        let array_of = |elem: &HirType| HirType::Array {
            elem: Box::new(elem.clone()),
            size: ArraySize::Static(SLOTS),
        };
        let row = InlineSlots {
            element: object.clone(),
            count: SLOTS,
            content: SlotContent::Value(ArrayElementCleanup::DtorThenFree(TypeId::new(1))),
        };
        let row_ty = array_of(&object);
        let grid = InlineSlots {
            element: row_ty.clone(),
            count: SLOTS,
            content: SlotContent::Row(Box::new(row)),
        };
        let mut ids = NodeIdAllocator::new(0);
        let local = HirExprKind::Local(LocalId::new(4));
        let array = ids.build_expr(Span::dummy(), array_of(&row_ty), local);

        let teardown = ids.build_slot_releases(&array, &grid, Span::dummy());

        let released: Vec<Vec<i128>> = block_of(&teardown)
            .stmts
            .iter()
            .flat_map(|row| block_of(row).stmts.iter().map(way_to_slot))
            .collect();
        assert_eq!(released, [[0, 0], [0, 1], [1, 0], [1, 1]]);

        let mut nodes = Ids::default();
        nodes.visit_stmt(&teardown);
        let distinct: HashSet<HirNodeId> = nodes.seen.iter().copied().collect();
        assert_eq!(distinct.len(), nodes.seen.len(), "a node id is minted once");
    }

    #[test]
    fn test_build_error_is_error_kind_with_fresh_id() {
        let mut c = Carrier {
            ids: NodeIdAllocator::new(0),
        };
        let e = c.build_error(Span::dummy(), HirType::Unit);
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(e.id, HirNodeId::new(0));
        assert_eq!(e.ty, HirType::Unit);
    }
}
