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

use std::collections::{HashMap, HashSet};

use axle_common::limits;
use axle_hir_core::ids::HirNodeId;
use axle_hir_core::stamp::Reason;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};
use axle_sema_kernel::bounds::{verdict, Bound, Index, Intervals, Obligation, Stores, Verdict};
use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::relational::{row_bound, tighten, Dbc, DiffKey, Graph, SENTINEL_KEY};

use super::call_site_verdicts::{CallSiteVerdicts, CallVisit, FaultProof, IndexWidth};
use super::flow;
use super::merge::{in_state, MergePins};
use crate::hir_analyses::relational;
use crate::hir_analyses::relational::domain::terms;
use crate::hir_analyses::relational::graph::cfg_types;
use crate::hir_analyses::relational::graph::record::Halves;
use crate::hir_analyses::relational::interproc::interface;
use crate::hir_analyses::relational::interproc::whole_program::{self, UnitSolution};
use crate::hir_analyses::relational::trace;

/// Per call node, what the caller's converged state proves about the actuals,
/// keyed by the callee's **canonical interface positions**
/// ([`interface::canonical_key`]) so the store outlives the caller's own
/// [`terms::KeyMap`] and any reader can interpret it from the parameter count
/// alone. Carries every difference relation among those terms — an index bound,
/// an offset bound, a size bound — never a fact about one of them in particular.
pub(crate) type InterfaceFacts = HashMap<HirNodeId, Dbc>;

/// The argument position the get/set bridge reads as the index: `recv.f(index, …)`,
/// with the receiver at position 0. Named here, where the bridge's `0 <= i <
/// ContainerSize(recv)` obligation is posed, and read from here by every site that
/// must agree on it — a divergence would have `fault_lower` discharge the wrong
/// argument and retarget the access with an unchecked index.
pub(crate) const BRIDGED_INDEX_POSITION: usize = 1;

/// Read the elisions, fault discharges and interface facts off a unit's
/// **already solved** state — the whole-program phase produced it under the
/// converged assumptions, so nothing is re-solved here.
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

    let mut outcome = SolveOutcome {
        elide: reader.elided_accesses(),
        ..SolveOutcome::default()
    };
    reader.harvest_call_sites(&mut outcome);
    outcome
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

    /// What each reached call site yields: the get/set bridge's discharge, its
    /// width witness, and the interface facts the callee meets over its callers.
    ///
    /// Harvested in the one read `run` performs, so the forward dataflow runs
    /// once per function.
    fn harvest_call_sites(&self, outcome: &mut SolveOutcome) {
        let name = self.unit.name.as_str();

        for site in self.unit.scan.call_sites() {
            let Lifted::Facts(d) = self.state_entering(site.node) else {
                continue;
            };

            let fault = match self.bridge_is_discharged(site, &d) {
                true => FaultProof::Discharged,
                false => FaultProof::Kept,
            };

            let width = match index_passed_a_width_gated_cast(site) {
                true => IndexWidth::Fits,
                false => IndexWidth::Unproven,
            };
            outcome.call_sites.record(CallVisit {
                node: site.hir_node,
                fault,
                width,
                facts: interface_facts_at(name, site, &d),
            });
        }
    }

    /// Whether `d` proves `0 ≤ i < ContainerSize(recv)` at a get/set-shaped
    /// call, which lets `fault_lower` retarget the fault to the raw access: a
    /// proof its dominating-guard walk cannot reach.
    ///
    /// It is the very obligation an `arr[i]` poses, with the container's logical
    /// size for the array length, asked through the same solver: `recv.get(i)`
    /// and `arr[i]` are proven by identical means or neither. A call of another
    /// shape poses nothing.
    fn bridge_is_discharged(&self, site: &cfg_types::CallSiteRec, d: &Dbc) -> bool {
        let receiver_size = site.args.first().and_then(|arg| arg.container_size);
        let index = site
            .args
            .get(BRIDGED_INDEX_POSITION)
            .and_then(|arg| arg.own);
        let (Some(receiver_size), Some(index)) = (receiver_size, index) else {
            return false;
        };

        let obligation = Obligation {
            index: Index::plain(index),
            bound: Bound::Key(receiver_size),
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

/// Whether the bridged index reached its term through `size_ctx`'s width-gated
/// narrowing peel (`TP >= size width`).
///
/// A discharged bridge then adds `0 <= X < size <= 2^(w-1)-1`, so the truncation
/// `X as TP` keeps its operand's value: the witness `width_stamp` writes on the
/// cast. Read where the discharge is decided, the only point both halves exist.
fn index_passed_a_width_gated_cast(site: &cfg_types::CallSiteRec) -> bool {
    site.args
        .get(BRIDGED_INDEX_POSITION)
        .is_some_and(|arg| arg.own_via_narrowing_peel)
}

/// What one solved unit yields to the passes downstream of the dataflow.
///
/// A named group rather than a tuple because the four travel together through
/// `run`'s accumulation and are otherwise four same-shaped sets, three of them
/// keyed by node id — exactly the inversion risk CONV-014 names.
#[derive(Default)]
pub(crate) struct SolveOutcome {
    /// Access sequence numbers whose bounds check the dataflow discharged.
    pub(crate) elide: HashSet<usize>,
    /// Every reached visit of a call node: its fault discharge, its width
    /// witness, and what it proves about the actuals.
    pub(crate) call_sites: CallSiteVerdicts,
}

/// One interface term of a call site, named by the key the caller's state
/// holds it under and by the callee's canonical key.
#[derive(Clone, Copy)]
struct InterfaceTerm {
    caller_key: u32,
    callee_key: u32,
}

/// The caller's proven relations among one call's actuals, stated over the
/// callee's canonical interface keys.
///
/// Each actual contributes the interface terms it can name — its own value
/// (`Param(i)`) and, when it is a bare place, its logical size
/// (`ContainerSize(Param(i))`). Every ordered pair of those is queried against
/// the caller's state and a finite bound is recorded, so the store carries
/// whatever holds — `i < recv.size()`, `off ≤ n`, `lo ≤ hi` — rather than one
/// distinguished relation. κ0 is included, so non-negativity crosses the
/// boundary like anything else.
fn interface_facts_at(fname: &str, cs: &cfg_types::CallSiteRec, d: &Dbc) -> Dbc {
    // Every interface term this call site can name. κ0 maps to itself.
    let mut terms_named = vec![InterfaceTerm {
        caller_key: SENTINEL_KEY,
        callee_key: SENTINEL_KEY,
    }];
    for (pos, arg) in cs.args.iter().enumerate() {
        let i = pos as u32;

        if let (Some(k), Some(c)) = (arg.own, interface::canonical_key(terms::Term::Param(i))) {
            terms_named.push(InterfaceTerm {
                caller_key: k,
                callee_key: c,
            });
        }

        let size_term = terms::Term::ContainerSize(terms::Place::Param(i));
        if let (Some(k), Some(c)) = (arg.container_size, interface::canonical_key(size_term)) {
            terms_named.push(InterfaceTerm {
                caller_key: k,
                callee_key: c,
            });
        }
    }

    // One relaxation per source, over one layout of the state: a row holds every
    // `hi − lo` the per-pair query would have asked for. The source's own entry
    // is `query_diff`'s `0`, not the row's (a cycle through it can tighten the
    // row entry, which the per-pair query never reads).
    let graph = Graph::of(d);
    let mut out = Dbc::new();

    for lo in &terms_named {
        let (row, _) = graph.relax(lo.caller_key, limits::REL_MAX_HOPS);
        for hi in &terms_named {
            if hi.callee_key == lo.callee_key {
                continue;
            }

            let c = if hi.caller_key == lo.caller_key {
                0
            } else {
                row_bound(&row, hi.caller_key)
            };

            if c < axle_interval::POS_INF {
                trace::interface_edge(fname, cs.hir_node, hi.callee_key, lo.callee_key, c);
                tighten(&mut out, DiffKey::new(hi.callee_key, lo.callee_key), c);
            }
        }
    }
    out
}
