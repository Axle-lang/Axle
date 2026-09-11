//! Project the relational fault discharges onto the call nodes they describe.
//!
//! Entry: the node-id set [`super::solve`] harvested — every call the converged
//! dataflow proved `0 <= i < ContainerSize(recv)` at. Exit: the same calls
//! carrying [`CallFaultDisposition::DischargedByRelation`], every other call
//! left at the fail-closed default.
//!
//! # Why the node and not only the set
//!
//! A discharge is a statement about one call site. Keyed by node id in a side
//! table it does not survive a clone: splicing a body into a call site and
//! monomorphising a template both renumber the nodes they copy, so the clone
//! either loses the discharge (a kept fault path — harmless) or inherits one
//! minted for an unrelated call (a bounds branch dropped on an access nothing
//! proved). A field is copied with the node.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    CallFaultDisposition, HirExpr, HirExprKind, HirNodeId, HirProgram, PassId, Reason, Stamped,
};

/// Write [`CallFaultDisposition::DischargedByRelation`] on every call in
/// `discharged`, and the fail-closed default on every other call.
///
/// Assigns rather than refines: this pass is the only writer of the
/// disposition, and it rebuilds its set from scratch each run, so a plan left
/// over from an earlier HIR shape must not survive a run that no longer proves
/// it.
pub(super) fn stamp(program: &mut HirProgram, discharged: &HashSet<HirNodeId>) {
    let mut w = FaultStamper { discharged };
    for f in program.iter_user_functions_mut() {
        w.visit_block(&mut f.body);
    }
}

struct FaultStamper<'a> {
    discharged: &'a HashSet<HirNodeId>,
}

impl HirVisitMut for FaultStamper<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        let proven = self.discharged.contains(&expr.id);
        if let HirExprKind::Call(c) = &mut expr.kind {
            if proven {
                c.effect.site_mut().fault = Stamped::new(
                    CallFaultDisposition::DischargedByRelation,
                    PassId::Relational,
                    Reason::RelationalUpperAndLower,
                );
            } else if let Some(site) = c.effect.site.as_mut() {
                // Only an already-allocated summary can hold a stale discharge;
                // allocating one to write the default into would defeat the
                // point of boxing it.
                site.fault = Stamped::conservative(CallFaultDisposition::MayFault);
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use std::iter;

    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirCallExpr, HirCallTarget, HirFunction, HirStmt, HirStmtKind,
        HirType,
    };

    use super::*;

    /// A call node at `id` with no arguments.
    fn call(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        )
    }

    fn program_with(calls: Vec<HirExpr>) -> HirProgram {
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            name: "f".into(),
            body: HirBlock::new(
                calls
                    .into_iter()
                    .map(|c| HirStmt::new(HirStmtKind::Expression(c), Span::dummy()))
                    .collect(),
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        });
        p
    }

    fn dispositions(p: &HirProgram) -> Vec<(HirNodeId, CallFaultDisposition)> {
        p.functions[0]
            .body
            .stmts
            .iter()
            .map(|s| {
                let HirStmtKind::Expression(e) = &s.kind else {
                    unreachable!("the fixture body is expression statements");
                };
                let HirExprKind::Call(c) = &e.kind else {
                    unreachable!("the fixture expressions are calls");
                };
                (e.id, c.effect.fault())
            })
            .collect()
    }

    /// The disposition on the node and the membership in the set must be the
    /// same statement about the same call. Checked with a discharged and an
    /// undischarged call in one body, so a writer that stamped every call
    /// would fail here.
    #[test]
    fn test_stamp_node_disposition_agrees_with_the_discharged_set() {
        let mut p = program_with(vec![call(10), call(11)]);
        let discharged: HashSet<HirNodeId> = iter::once(HirNodeId::new(10)).collect();
        stamp(&mut p, &discharged);
        assert_eq!(
            dispositions(&p),
            vec![
                (
                    HirNodeId::new(10),
                    CallFaultDisposition::DischargedByRelation
                ),
                (HirNodeId::new(11), CallFaultDisposition::MayFault),
            ]
        );
    }

    /// Nothing proven anywhere leaves every call on the fail-closed default,
    /// and allocates no site summary — the shape an un-run analysis produces.
    #[test]
    fn test_stamp_empty_set_leaves_every_call_fail_closed() {
        let mut p = program_with(vec![call(10)]);
        stamp(&mut p, &HashSet::new());
        assert_eq!(
            dispositions(&p),
            vec![(HirNodeId::new(10), CallFaultDisposition::MayFault)]
        );
        let HirStmtKind::Expression(e) = &p.functions[0].body.stmts[0].kind else {
            unreachable!("the fixture body is one expression statement");
        };
        let HirExprKind::Call(c) = &e.kind else {
            unreachable!("the fixture expression is a call");
        };
        assert!(
            c.effect.site.is_none(),
            "an unstamped call allocates nothing"
        );
    }

    /// A discharge the current solve no longer proves must not survive on the
    /// node: a stale one drops a bounds branch on an access nothing proved.
    #[test]
    fn test_stamp_rerun_clears_a_discharge_the_set_no_longer_names() {
        let mut p = program_with(vec![call(10)]);
        stamp(&mut p, &iter::once(HirNodeId::new(10)).collect());
        stamp(&mut p, &HashSet::new());
        assert_eq!(
            dispositions(&p),
            vec![(HirNodeId::new(10), CallFaultDisposition::MayFault)]
        );
    }
}
