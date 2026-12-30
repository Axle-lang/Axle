//! What this pass tells the decision journal — the two shapes of verdict it
//! files, and the node each is anchored at.
//!
//! # Pipeline role
//!
//! Reporting only: nothing here reads or writes the HIR. The hoist decides in
//! [`super::forof`] / [`super::whileloop`] (per loop) and [`super::scan`] (per
//! access); this module is where those two verdicts are spelled, so the pass
//! has one place that answers "what does a reader see".
//!
//! # The two tiers, and why both exist
//!
//! A per-access verdict says whether the preheader precheck covered *this*
//! `arr[i]`. It is written by the guard flipper, which runs only on a loop that
//! passed every soundness gate — so on its own it reports nothing at all about
//! a loop the pass abandoned, and the reader gets the refusals of `range` and
//! `bounds_dom`, which decline on that same loop when the hoist succeeds.
//! [`loop_declined`] is the missing half: one verdict for the region, naming the
//! premise the whole body failed.

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::stamp::Reason;

use axle_hir::expr::HirExpr;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

/// The pass's schedule label, and the name a journal row carries.
const PASS: &str = "loop_bounds_hoist";

/// Whether a preheader precheck covers an access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Coverage {
    Covered,
    Uncovered,
}

impl Coverage {
    pub(super) fn of(covered: bool) -> Self {
        if covered {
            Coverage::Covered
        } else {
            Coverage::Uncovered
        }
    }
}

/// One access's verdict, as the journal reports it.
///
/// A refusal here means the preheader precheck did not cover this access — the
/// index is not the loop's induction variable, or the receiver was not among
/// the arrays the precheck proved. Both are the same missing premise from the
/// reader's side: nothing hoisted covers it.
pub(super) fn access(node: HirNodeId, coverage: Coverage) -> Decision {
    Decision {
        pass: PASS,
        function: None,
        node: Some(node),
        subject: Subject::BoundsCheck,
        outcome: match coverage {
            Coverage::Covered => Outcome::Applied(Reason::HoistedPrecheck),
            Coverage::Uncovered => Outcome::Declined(Blocker::NoUpperRelation),
        },
        detail: "preheader precheck coverage".to_string(),
    }
}

/// File the refusal of a whole loop, anchored at its bound.
///
/// Filed once per loop, not once per access: the premise is missing for the
/// whole body, and repeating it per index would bury the per-access verdicts it
/// is not comparable to. Anchored at the bound's node because that is the term
/// the reader has to change — and it is the one node of the loop every gate
/// already holds.
///
/// Only loops whose *shape* qualified reach here. A `for` over an inclusive
/// range or a non-counted `while` was never a hoist candidate, and reporting a
/// missing premise for every loop in the program would answer a question nobody
/// asked at the cost of burying the ones they did.
pub(super) fn loop_declined(bound: &HirExpr, blocker: Blocker, detail: &'static str) {
    let node = bound.id;
    record(move || Decision {
        pass: PASS,
        function: None,
        node: Some(node),
        subject: Subject::BoundsCheck,
        outcome: Outcome::Declined(blocker),
        detail: detail.to_string(),
    });
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::HirExprKind;

    use super::*;

    fn bound(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(4),
        )
    }

    /// The elided access is reported under the rule that elided it, so a reader
    /// who finds the guard gone can name what removed it.
    #[test]
    fn test_access_elided_is_applied_under_the_hoist_rule() {
        let d = access(HirNodeId::new(7), Coverage::Covered);
        assert_eq!(d.outcome, Outcome::Applied(Reason::HoistedPrecheck));
        assert_eq!(d.node, Some(HirNodeId::new(7)));
    }

    /// An access the precheck did not cover is a refusal, not an absence.
    #[test]
    fn test_access_not_covered_is_declined() {
        assert_eq!(
            access(HirNodeId::new(7), Coverage::Uncovered).outcome,
            Outcome::Declined(Blocker::NoUpperRelation)
        );
    }

    /// Node 0 is a node like any other — it is mintable, and the first
    /// expression a program lowers carries it. A verdict about it is reported
    /// about it, because the alternative reads a real site as "no site" and
    /// drops it from every query that places a decision.
    #[test]
    fn test_access_at_node_zero_is_reported_like_any_other() {
        assert_eq!(
            access(HirNodeId::new(0), Coverage::Covered).node,
            Some(HirNodeId::new(0))
        );
    }

    /// The loop-level refusal reaches the journal, carrying the premise and the
    /// bound it was posed against.
    #[test]
    fn test_loop_declined_files_the_premise_at_the_bound() {
        let r = axle_sema_decisions::recorder().expect("a fresh thread is not recording");
        loop_declined(&bound(11), Blocker::LoopContainsCall, "a call in the body");
        let log = r.take();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].pass, PASS);
        assert_eq!(log[0].node, Some(HirNodeId::new(11)));
        assert_eq!(log[0].outcome, Outcome::Declined(Blocker::LoopContainsCall));
        assert_eq!(log[0].detail, "a call in the body");
    }
}
