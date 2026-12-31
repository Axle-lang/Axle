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
use axle_hir_core::ty::HirType;

use crate::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirUnaryExpr};
use crate::program::NodeIdAllocator;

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
    use axle_hir_core::ids::HirNodeId;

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
