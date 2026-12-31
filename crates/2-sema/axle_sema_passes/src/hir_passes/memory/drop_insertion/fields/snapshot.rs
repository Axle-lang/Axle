//! The snapshot a displaced field value is released from.
//!
//! A store that displaces a value reads it into a temp before the store runs
//! and releases the temp after it. Taking the value first means everything the
//! store evaluates sees the field as it was; releasing it last means the field
//! already names its replacement while the old value's teardown runs. Both the
//! owned-field reclaim (`field_store`) and the `Shared<T>` field reclaim
//! (`reclaim::shared_reclaim`) bind their snapshot here, so the two cannot order
//! a read, a store and a release differently.
//!
//! Entry: the expression that reads the value a store is about to displace.
//! Exit: a `VariableDecl` of the temp pushed to the caller's statement list, and
//! the temp's id.

use axle_diagnostics::Span;
use axle_hir_core::ids::{LocalId, TypeId};
use axle_hir_core::positions::FieldIndex;

use axle_hir::build::{refresh_subtree_ids, HeldValue, NodeBuilder, Release};
use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr};
use axle_hir::stmt::HirStmt;

use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;
use crate::hir_passes::synth_destructors::field_cleanup::OwnedField;

/// The field a store writes: its receiver, its flattened index and the class
/// that declares it.
#[derive(Clone, Copy)]
pub(super) struct FieldPlace<'a> {
    pub(super) receiver: &'a HirExpr,
    pub(super) index: FieldIndex,
    pub(super) origin: TypeId,
}

impl Walker<'_> {
    /// Bind `held` to a fresh temp, pushing its declaration to `out`.
    pub(in super::super) fn snapshot_into_temp(
        &mut self,
        mut held: HirExpr,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> LocalId {
        refresh_subtree_ids(&mut held, self.ids);
        let (snapshot, declaration) = self.hoist_into_temp(held, span);
        out.push(declaration);
        snapshot
    }

    /// Snapshot the value `place` holds into `out` and return the release of
    /// that snapshot, for the caller to splice after the store.
    pub(super) fn snapshot_displaced_field(
        &mut self,
        place: FieldPlace<'_>,
        span: Span,
        field: &OwnedField,
        out: &mut Vec<HirStmt>,
    ) -> HirStmt {
        let read = HirFieldExpr::new(Box::new(place.receiver.clone()), place.index, place.origin);
        let held = self.build_expr(span, field.ty.clone(), HirExprKind::Field(read));
        let snapshot = self.snapshot_into_temp(held, span, out);
        let displaced = self.build_expr(span, field.ty.clone(), HirExprKind::Local(snapshot));
        Release::Owned(field.cleanup.clone()).statement_over(
            HeldValue::unproven(displaced),
            self,
            span,
        )
    }
}
