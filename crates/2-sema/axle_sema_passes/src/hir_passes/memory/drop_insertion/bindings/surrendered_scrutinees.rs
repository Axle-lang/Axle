//! The `borrowed` enum parameters a `match` takes over from every caller.
//!
//! A payload binder `payload_binder_move` stamped under a parameter scrutinee
//! is the decision that every caller surrendered the enum, so this scan reads
//! the stamp and nothing else: the ledger's seeding and the entry bindings ask
//! the one answer, and cannot disagree about which parameters the callee
//! releases although they are declared borrowed.
//!
//! Entry: one body with its binder stamps. Exit: the parameters it takes over.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::pattern::HirPattern;
use axle_hir::program::HirFunction;
use axle_hir::visitor;
use axle_hir::visitor::HirVisit;

/// The parameters a `match` of this body takes over from its callers.
///
/// Read off the stamp, not re-derived: `payload_binder_move` stamps a binder of
/// a parameter scrutinee only when every caller surrenders the enum and the
/// `match` is its one reading, so a stamped binder under a parameter *is* the
/// decision, and the two passes cannot disagree about it.
pub(in super::super) struct SurrenderedScrutinees<'a> {
    taken_over_binders: &'a HashSet<LocalId>,
    params: HashSet<ParamId>,
}

impl SurrenderedScrutinees<'_> {
    /// The parameters of `f` this scope releases although they are declared
    /// borrowed. Asked twice — by the ledger, which must not withhold them as
    /// the caller's, and by the entry bindings — so it is one answer.
    pub(in super::super) fn of(f: &HirFunction) -> HashSet<ParamId> {
        let taken_over_binders = f.locals_stamped(|local| local.binder_owns_payload);
        let mut scan = SurrenderedScrutinees {
            taken_over_binders: &taken_over_binders,
            params: HashSet::new(),
        };
        scan.visit_block(&f.body);
        scan.params
    }

    /// `true` when `pattern` binds a payload the binder took over.
    fn hands_a_binder_on(&self, pattern: &HirPattern) -> bool {
        let HirPattern::EnumVariant { bindings, .. } = pattern else {
            return false;
        };
        bindings
            .iter()
            .any(|(_, binder)| self.taken_over_binders.contains(binder))
    }
}

impl HirVisit for SurrenderedScrutinees<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Match(m) = &expr.kind {
            if let HirExprKind::Param(param) = &m.scrutinee.kind {
                if m.arms
                    .iter()
                    .any(|arm| self.hands_a_binder_on(&arm.pattern))
                {
                    self.params.insert(*param);
                }
            }
        }
        visitor::walk_hir_expr(self, expr);
    }
}
