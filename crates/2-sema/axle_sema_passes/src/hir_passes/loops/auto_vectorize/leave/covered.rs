//! The scalar remainder's guards the vector loop already paid for.
//!
//! Every guarded access of the loop owes a precheck the vector loop restates
//! against the end of the whole range, emitted once whenever that range is not
//! empty ([`super::loops`]). The remainder walks the last values of the same
//! range through the same accesses, so each of them sits inside a span that has
//! been checked: its own guard can only trap where the precheck already did.
//!
//! Entry: the original body and the indices the entry door recorded as
//! prechecked. Exit: a copy of the body whose prechecked accesses are `Elided`
//! under [`Reason::HoistedPrecheck`]; every other access keeps its stamp.

use std::collections::HashSet;

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::verdict::BoundsCheckPolicy;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_lvalue_mut, HirVisitMut};

use crate::hir_passes::loops::auto_vectorize::site::LoopSite;

/// The verdict on a remainder access the restated guard covers.
const COVERED: Stamped<BoundsCheckPolicy> = Stamped {
    value: BoundsCheckPolicy::Elided,
    by: PassId::AutoVectorize,
    why: Reason::HoistedPrecheck,
};

impl LoopSite {
    /// The body the scalar remainder runs: the original one, its prechecked
    /// accesses unguarded.
    pub(super) fn remainder_body(&self) -> HirBlock {
        let mut body = self.body.clone();
        if !self.prechecked.is_empty() {
            Covered {
                prechecked: &self.prechecked,
            }
            .visit_block(&mut body);
        }
        body
    }
}

struct Covered<'a> {
    prechecked: &'a HashSet<HirNodeId>,
}

impl HirVisitMut for Covered<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Index(index) = &mut expr.kind {
            if self.prechecked.contains(&index.idx.id) {
                index.set_check(COVERED);
            }
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        let covered = match lvalue {
            HirLValue::Index { idx, .. } => self.prechecked.contains(&idx.id),
            HirLValue::Local(_)
            | HirLValue::Param(_)
            | HirLValue::Field { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => false,
        };

        if covered {
            lvalue.set_index_check(COVERED);
        }
        walk_hir_lvalue_mut(self, lvalue);
    }
}
