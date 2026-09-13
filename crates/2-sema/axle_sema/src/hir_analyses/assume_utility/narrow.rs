//! Writing the withheld verdict onto the HIR.
//!
//! The sibling module decides *which* proven bounds are inert; this one records
//! that verdict where codegen reads it. The split is the same one the
//! relational engine draws between `solve` and `fault_stamp`: deciding and
//! stamping are different jobs, and keeping them apart is what lets the
//! decision be re-derived without touching the program.

use std::collections::HashSet;

use axle_hir::visitor::{self, HirVisitMut};
use axle_hir::{HirExpr, HirExprKind, HirNodeId, HirProgram, PassId, ProvenRange, Reason};

/// Narrow every argument range named by `inert` from `Proven` to
/// [`ProvenRange::ProvenButInert`] — the bound stays, the announcement is
/// withheld.
///
/// Narrowing only, never restoring: `range` assigns each call's whole
/// `arg_ranges` list on the run that fills the set this pass filters, so an
/// argument dropped from `inert` gets its `Proven` back from there, and this
/// pass never has to reconstruct a reason it did not write.
pub(super) fn narrow_inert_arg_ranges(program: &mut HirProgram, inert: &HashSet<HirNodeId>) {
    if inert.is_empty() {
        return;
    }
    let mut w = InertNarrower { inert };
    for f in &mut program.functions {
        visitor::walk_hir_block_mut(&mut w, &mut f.body);
    }
}

struct InertNarrower<'a> {
    inert: &'a HashSet<HirNodeId>,
}

impl HirVisitMut for InertNarrower<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Call(call) = &mut expr.kind {
            // The argument ids are read before the summary is borrowed mutably.
            // An absent or empty `arg_ranges` means nothing was proved at this
            // call, and there is nothing to withhold.
            let ids: Vec<HirNodeId> = call.args.iter().map(|a| a.id).collect();
            if let Some(site) = call.effect.site.as_mut() {
                for (arg_id, slot) in ids.iter().zip(site.arg_ranges.iter_mut()) {
                    if !self.inert.contains(arg_id) {
                        continue;
                    }
                    if let ProvenRange::Proven(iv) = slot.value {
                        slot.refine(
                            ProvenRange::ProvenButInert(iv),
                            PassId::AssumeUtility,
                            Reason::ProvenBoundIsInert,
                        );
                    }
                }
            }
        }
        visitor::walk_hir_expr_mut(self, expr);
    }
}
