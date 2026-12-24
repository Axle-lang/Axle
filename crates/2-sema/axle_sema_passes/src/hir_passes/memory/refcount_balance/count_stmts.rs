//! The two statements this pass emits: a count raised over an aliased source,
//! and the count a rebound local gives back.
//!
//! Entry: the source or the local, with the nullability its binding was stamped
//! with. Exit: a statement of its own node ids, guarded for null when the
//! operand may hold one.

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::PointerNullability;

use axle_hir::build::{refresh_subtree_ids, NodeBuilder};
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirStmt, HirStmtKind};

use super::Walker;

impl Walker<'_> {
    fn nullability_of(&self, operand: &HirExpr) -> PointerNullability {
        operand.binding_operand_nullability(
            |id| self.local_nullability.get(&id).copied(),
            |id| self.param_nullability.get(&id).copied(),
        )
    }

    /// Build a `RefcountInc` over an aliased `HeapShared` *source
    /// expression* — a bare `Local`, or a pure `Field` / `Index` /
    /// `Deref` projection chain (`obj.shared`, `arr[i]`, `*p`). The
    /// operand is cloned and its node ids refreshed so it does not
    /// collide with the original read.
    pub(super) fn mk_inc_stmt(&mut self, source: &HirExpr, span: Span) -> HirStmt {
        let class_id = source.ty.peel_class_id();
        let mut inner = source.clone();
        refresh_subtree_ids(&mut inner, self.ids);
        let inc = self.build_expr(
            span,
            HirType::Unit,
            HirExprKind::RefcountInc {
                // A zeroed slot (or a local bound from one) holds a null its
                // non-nullable type denies.
                nullability: self.nullability_of(&inner),
                class_id,
                inner: Box::new(inner),
                atomicity: Default::default(),
            },
        );
        HirStmt::new(HirStmtKind::Expression(inc), span)
    }

    /// Forge a bare `RefcountDec` over the OLD referent a `q = p` reassign
    /// drops. Distinct from `emit_dec::mk_dec_stmt`, which *selects* the
    /// cleanup shape (array / weak / enum / owned-object / refcount) — this
    /// one only ever produces a `RefcountDec`.
    pub(super) fn mk_refcount_dec_stmt(
        &mut self,
        local: LocalId,
        local_ty: HirType,
        span: Span,
    ) -> HirStmt {
        let class_id = local_ty.peel_class_id();
        let inner = self.build_expr(span, local_ty, HirExprKind::Local(local));
        let dec = self.build_expr(
            span,
            HirType::Unit,
            HirExprKind::RefcountDec {
                nullability: self.nullability_of(&inner),
                class_id,
                inner: Box::new(inner),
                atomicity: Default::default(),
                last_drop: Default::default(),
            },
        );
        HirStmt::new(HirStmtKind::Expression(dec), span)
    }
}
