//! Reading the solved state — what one unit yields to the passes downstream.
//!
//! The whole-program fixpoint (`SolveContext::refine`) produces a converged
//! state per unit; nothing here re-solves anything. This module asks that state
//! the questions the consumers need answered, once, in the single pass `run`
//! already performs:
//!
//!   * which accesses may drop their bounds guard,
//!   * which `recv.get(i)` / `recv.set(i, v)` calls have their fault discharged,
//!   * which of those additionally witness that their index cast is
//!     value-preserving ([`width_stamp`](super::width_stamp)),
//!   * what each call site proves about its actuals, over the callee's canonical
//!     interface keys.
//!
//! Entry: a solved [`whole_program::UnitState`]. Exit: a [`SolveOutcome`],
//! everything empty when the unit did not converge — the fail-closed answer.

use std::collections::HashSet;

use axle_common::limits;
use axle_hir_core::ids::HirNodeId;
use axle_hir_core::stamp::Reason;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};
use axle_sema_kernel::bounds::{verdict, Bound, Index, Intervals, Obligation, Stores, Verdict};
use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::relational::Dbc;

use super::call_site_verdicts::{CallSiteVerdicts, CallVisit, FaultProof, IndexWidth};
use super::flow;
use super::harvest::Harvest;
use super::merge::{in_state, MergePins};
use crate::hir_analyses::relational;
use crate::hir_analyses::relational::graph::cfg_types;
use crate::hir_analyses::relational::graph::record::Halves;
use crate::hir_analyses::relational::interproc::whole_program::{self, UnitSolution};
use crate::hir_analyses::relational::trace;

/// Read what the unit's [`Harvest`] asks off its **already solved** state — the
/// whole-program phase produced it under the converged assumptions, so nothing is
/// re-solved here.
///
/// A unit that did not converge yields nothing: no elision, and no interface
/// fact for its call sites.
pub(crate) fn solve(unit: &whole_program::Unit, solved: &whole_program::UnitState) -> SolveOutcome {
    let Some(UnitSolution { entry, out }) = solved else {
        trace::no_converge(unit.name.as_str());
        return SolveOutcome::default();
    };

    let reader = SolvedUnit {
        unit,
        entry,
        out,
        pins: MergePins::of(&unit.scan),
        intervals: Intervals::new(),
    };

    SolveOutcome {
        elide: reader.elided_accesses(),
        call_sites: reader.call_site_verdicts(),
    }
}

/// One unit's converged states, and what a question about them reads.
struct SolvedUnit<'a> {
    unit: &'a whole_program::Unit<'a>,
    entry: &'a Dbc,
    out: &'a [flow::NodeFacts],
    pins: MergePins,
    /// The interval half of the store, left empty: every per-term fact this pass
    /// proves is already a difference edge against κ0 (non-negativity included,
    /// injected at every node), and a bound is the minimum of what the two
    /// stores say, so restating those floors as `[0, +∞)` would change no answer.
    intervals: Intervals,
}

impl SolvedUnit<'_> {
    /// The facts holding as control enters `node`, before its own write: the
    /// merge of its predecessors' out-states, which is what an access or a call
    /// at that node is judged under.
    fn state_entering(&self, node: usize) -> flow::NodeFacts {
        in_state(
            self.unit.scan.preds(),
            self.out,
            self.entry,
            node,
            &self.pins,
        )
    }

    /// Whether `d` proves `0 ≤ index < bound`, by half.
    ///
    /// Asked through `verdict` rather than `discharge`, which is
    /// `verdict(..).proven()`: the same decision on the same evidence, with the
    /// two halves kept for the journal and the trace.
    fn verdict(&self, obligation: &Obligation, d: &Dbc) -> Verdict {
        let stores = Stores {
            intervals: &self.intervals,
            diffs: d,
        };
        verdict(obligation, stores, limits::REL_MAX_HOPS)
    }

    /// The access sequence numbers whose bounds check the state discharges.
    ///
    /// An access the solver never reached is journalled apart from a refused
    /// one: it is an obligation never posed, and sends a reader to a dataflow
    /// gap where a refusal sends them to a missing relation.
    fn elided_accesses(&self) -> HashSet<usize> {
        let name = self.unit.name.as_str();
        let mut elide = HashSet::new();

        for rec in self.unit.scan.accesses() {
            let Lifted::Facts(d) = self.state_entering(rec.node) else {
                journal(
                    rec.hir_node,
                    Subject::BoundsCheck,
                    Outcome::Declined(Blocker::ObligationNeverPosed),
                    || format!("#{} no lifted state at this access", rec.seq),
                );
                trace::bounds_unlifted(name, rec.seq, rec.node);
                continue;
            };

            let obligation = Obligation {
                index: Index {
                    base: rec.idx_key,
                    shift: rec.shift_key,
                    off: rec.off,
                },
                bound: Bound::Key(rec.len_key),
            };

            let v = self.verdict(&obligation, &d);
            let discharged = match rec.halves {
                Halves::Both => v.proven(),
                Halves::UpperOnly => v.upper,
            };

            let outcome = match (rec.halves, discharged) {
                (Halves::UpperOnly, true) => Outcome::Applied(Reason::RelationalUpperBound),
                (Halves::UpperOnly, false) => Outcome::Declined(Blocker::NoUpperRelation),
                (Halves::Both, _) => outcome_of(v),
            };
            journal(rec.hir_node, Subject::BoundsCheck, outcome, || {
                decision_detail(rec.seq, &obligation, v)
            });
            trace::bounds_decision(name, rec.seq, rec.node, &obligation, v);

            if discharged {
                elide.insert(rec.seq);
            }
        }
        elide
    }

    /// What each reached call site yields, of those the unit is read for: the
    /// get/set bridge's discharge, its width witness, and the interface facts the
    /// callee meets over its callers.
    ///
    /// Harvested in the one read `run` performs, so the forward dataflow runs
    /// once per function.
    fn call_site_verdicts(&self) -> CallSiteVerdicts {
        let harvest = self.unit.harvest;
        let mut verdicts = CallSiteVerdicts::default();

        for site in self.unit.scan.call_sites() {
            if !harvest.reads(site) {
                continue;
            }
            let Lifted::Facts(d) = self.state_entering(site.node) else {
                continue;
            };

            let fault = match self.bridge_is_discharged(site, &d) {
                true => FaultProof::Discharged,
                false => FaultProof::Kept,
            };

            let width = match site.index_passed_a_width_gated_cast() {
                true => IndexWidth::Fits,
                false => IndexWidth::Unproven,
            };

            let facts = match harvest {
                Harvest::EveryFact => site.interface_facts(&self.unit.name, &d),
                Harvest::Elisions | Harvest::ElisionsAndFaults => Dbc::new(),
            };

            verdicts.record(CallVisit {
                node: site.hir_node,
                fault,
                width,
                facts,
            });
        }
        verdicts
    }

    /// Whether `d` proves `0 ≤ i < ContainerSize(recv)` at a get/set-shaped
    /// call, which lets `fault_lower` retarget the fault to the raw access: a
    /// proof its dominating-guard walk cannot reach. A call of another shape poses
    /// nothing.
    fn bridge_is_discharged(&self, site: &cfg_types::CallSiteRec, d: &Dbc) -> bool {
        let Some(obligation) = site.bridged_access() else {
            return false;
        };

        let v = self.verdict(&obligation, d);
        journal(
            site.hir_node,
            Subject::FaultDisposition,
            outcome_of(v),
            || format!("upper={} lower={}", v.upper, v.lower),
        );
        trace::fault_discharge(self.unit.name.as_str(), site.hir_node, v);
        v.proven()
    }
}

/// The journal line of one bounds decision: the obligation and its two halves.
fn decision_detail(seq: usize, obligation: &Obligation, v: Verdict) -> String {
    let Index { base, shift, off } = obligation.index;
    let bound = obligation.bound;
    let (upper, lower) = (v.upper, v.lower);
    format!(
        "#{seq} idx=k{base} shift={shift:?} off={off} bound={bound:?} upper={upper} lower={lower}"
    )
}

/// The journal's reading of a verdict: the missing half named, where the trace
/// line can only show `upper=false lower=true` for a reader to interpret.
fn outcome_of(v: Verdict) -> Outcome {
    if v.proven() {
        Outcome::Applied(Reason::RelationalUpperAndLower)
    } else if !v.upper {
        Outcome::Declined(Blocker::NoUpperRelation)
    } else {
        Outcome::Declined(Blocker::IndexNotProvenNonNegative)
    }
}

/// Record one decision of this pass about `node` in the decision journal.
fn journal(node: HirNodeId, subject: Subject, outcome: Outcome, detail: impl FnOnce() -> String) {
    record(|| Decision {
        pass: relational::PASS_NAME,
        function: None,
        node: Some(node),
        subject,
        outcome,
        detail: detail(),
    });
}

/// What one solved unit yields to the passes downstream of the dataflow.
#[derive(Default)]
pub(crate) struct SolveOutcome {
    /// Access sequence numbers whose bounds check the dataflow discharged.
    pub(crate) elide: HashSet<usize>,
    /// Every reached visit of a call node: its fault discharge, its width
    /// witness, and what it proves about the actuals.
    pub(crate) call_sites: CallSiteVerdicts,
}
