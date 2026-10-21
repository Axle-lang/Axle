//! Reading the solved state — what one unit yields to the passes downstream.
//!
//! The whole-program fixpoint (`whole_program::refine`) produces a converged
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
use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::{HirNodeId, Reason};

use axle_sema_kernel::bounds::{verdict, Bound, Index, Intervals, Obligation, Stores};
use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::interval;
use axle_sema_kernel::relational::{row_bound, tighten, Dbc, DiffKey, Graph};

use super::merge::{in_state, MergePins};
use crate::hir_analyses::relational;
use crate::hir_analyses::relational::domain::terms;
use crate::hir_analyses::relational::graph::cfg_types;
use crate::hir_analyses::relational::interproc::interface;
use crate::hir_analyses::relational::interproc::whole_program;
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
pub(crate) fn solve(unit: &whole_program::Unit, solved: &whole_program::UnitState) -> SolveOutcome {
    let fname = unit.name.as_str();
    let Some((entry, out)) = solved else {
        // No convergence ⟹ nothing trusted — no elision, and no interface fact
        // for this function's call sites (fail closed).
        trace::no_converge(fname);
        return SolveOutcome::default();
    };
    let scan = &unit.scan;
    let pins = MergePins::of(scan);
    // The interval half of the store stays empty: every per-term fact this pass
    // proves is already a difference edge against κ0 (non-negativity included,
    // injected at every node by `consume::nonneg_edges`), and `diff_ub` takes the
    // minimum of what the two stores say, so restating those floors as
    // `[0, +∞)` intervals would change no answer.
    let intervals = Intervals::new();

    // At each access, the facts holding are the node's IN-state (the merge of
    // predecessor out-states), before the node's own write.
    let mut elide = HashSet::new();
    for rec in scan.accesses() {
        let Lifted::Facts(d) = in_state(scan.preds(), out, entry, rec.node, &pins) else {
            // The decision journal records the access the solver never reached —
            // not a refused obligation but one never posed. The distinction sends
            // a reader to two different places (a dataflow gap vs a missing
            // relation), so it is named here where the two are told apart.
            record(|| Decision {
                pass: relational::PASS_NAME,
                function: None,
                node: Some(rec.hir_node),
                subject: Subject::BoundsCheck,
                outcome: Outcome::Declined(Blocker::ObligationNeverPosed),
                detail: format!("#{} no lifted state at this access", rec.seq),
            });
            trace::bounds_unlifted(fname, rec.seq, rec.node);
            continue;
        };
        let o = Obligation {
            index: Index {
                base: rec.idx_key,
                shift: rec.shift_key,
                off: rec.off,
            },
            bound: Bound::Key(rec.len_key),
        };
        // Asked through `verdict` rather than `discharge` so the two halves reach
        // the trace. `discharge` *is* `verdict(..).proven()`, so this is the same
        // decision taken on the same evidence — only the reason survives it.
        let stores = Stores {
            intervals: &intervals,
            diffs: &d,
        };
        let v = verdict(&o, stores, limits::REL_MAX_HOPS);
        // The journal gets the verdict the trace line reports — two consumers, one
        // decision. Naming the *missing half* is what the trace line could only
        // imply: `upper=false lower=true` is a shape to interpret, `NoUpperRelation`
        // is an answer.
        record(|| Decision {
            pass: relational::PASS_NAME,
            function: None,
            node: Some(rec.hir_node),
            subject: Subject::BoundsCheck,
            outcome: if v.proven() {
                Outcome::Applied(Reason::RelationalUpperAndLower)
            } else if !v.upper {
                Outcome::Declined(Blocker::NoUpperRelation)
            } else {
                Outcome::Declined(Blocker::IndexNotProvenNonNegative)
            },
            detail: format!(
                "#{} idx=k{} shift={:?} off={} bound={:?} upper={} lower={}",
                rec.seq, o.index.base, o.index.shift, o.index.off, o.bound, v.upper, v.lower
            ),
        });
        trace::bounds_decision(fname, rec.seq, rec.node, &o, v);
        if v.proven() {
            elide.insert(rec.seq);
        }
    }

    // The bridge to `fault_lower` (the get/set idiom): where the dataflow proves
    // `0 <= i < ContainerSize(recv)` at a call node, record its `HirNodeId` so
    // `fault_lower` can retarget the fault to the raw access, a proof its
    // dominating-guard walk cannot reach. Only a resolved bounded accessor consumes it.
    //
    // The interface facts: the caller's difference relations among the actuals, at
    // this call node, renamed into the callee's canonical key space; the callee meets
    // these over all call sites for what *every* caller guarantees. Harvested in the
    // solve `run` already performs, so the forward dataflow runs once per function.
    let mut discharged: HashSet<HirNodeId> = HashSet::new();
    let mut width_fit: HashSet<HirNodeId> = HashSet::new();
    let mut facts: InterfaceFacts = HashMap::new();
    for cs in scan.call_sites() {
        let Lifted::Facts(d) = in_state(scan.preds(), out, entry, cs.node, &pins) else {
            continue;
        };
        // The get/set bridge: upper `i < ContainerSize(recv)` (`i − cs ≤ −1`) AND
        // lower `i ≥ 0` (`0 − i ≤ 0`). Both proven ⟹ `fault_lower` retargets to
        // the raw access. Present only for a get/set-shaped call (recv = the
        // receiver's `ContainerSize`, index = the bridged argument's term key).
        if let (Some(recv_cs), Some(k)) = (
            cs.args.first().and_then(|a| a.container_size),
            cs.args.get(BRIDGED_INDEX_POSITION).and_then(|a| a.own),
        ) {
            // The very obligation an `arr[i]` poses — `0 ≤ i < size`, the container's
            // logical size for the array length — asked through the same solver so the
            // two cannot drift: `recv.get(i)` and `arr[i]` are proven by identical means or neither.
            let o = Obligation {
                index: Index::plain(k),
                bound: Bound::Key(recv_cs),
            };
            let stores = Stores {
                intervals: &intervals,
                diffs: &d,
            };
            let v = verdict(&o, stores, limits::REL_MAX_HOPS);
            // The journal keeps the fault-discharge decision, by half — a read keeps
            // its nullable box unless *both* bounds are proven. `upper=false
            // lower=true` is a shape to interpret; the named blocker is an answer.
            record(|| Decision {
                pass: relational::PASS_NAME,
                function: None,
                node: Some(cs.hir_node),
                subject: Subject::FaultDisposition,
                outcome: if v.proven() {
                    Outcome::Applied(Reason::RelationalUpperAndLower)
                } else if !v.upper {
                    Outcome::Declined(Blocker::NoUpperRelation)
                } else {
                    Outcome::Declined(Blocker::IndexNotProvenNonNegative)
                },
                detail: format!("upper={} lower={}", v.upper, v.lower),
            });
            trace::fault_discharge(fname, cs.hir_node, v);
            if v.proven() {
                discharged.insert(cs.hir_node);
                // The same verdict, read for its width consequence: the index actual
                // reached its term through `size_ctx`'s width-gated narrowing peel
                // (`TP >= size width`) and the verdict added `0 <= X < size <= 2^(w-1)-1`,
                // so the truncation `X as TP` keeps its operand's value — the witness
                // `width_stamp` writes on the cast. Harvested here, the only point at
                // which both halves exist.
                if cs
                    .args
                    .get(BRIDGED_INDEX_POSITION)
                    .is_some_and(|a| a.own_via_narrowing_peel)
                {
                    width_fit.insert(cs.hir_node);
                }
            }
        }
        let site = interface_facts_at(fname, cs, &d);
        if !site.is_empty() {
            facts.insert(cs.hir_node, site);
        }
    }

    SolveOutcome {
        elide,
        discharged,
        width_fit,
        facts,
    }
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
    /// Call nodes proven `0 <= i < ContainerSize(recv)`.
    pub(crate) discharged: HashSet<HirNodeId>,
    /// The subset of `discharged` whose index actual was a width-gated
    /// narrowing cast, so the truncation is value-preserving.
    pub(crate) width_fit: HashSet<HirNodeId>,
    /// What this unit's call sites prove about their actuals.
    pub(crate) facts: InterfaceFacts,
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
    // (caller-side key, callee-side canonical key) for every interface term this
    // call site can name.
    let mut pairs: Vec<(u32, u32)> = vec![(0, 0)]; // κ0 maps to itself
    for (pos, arg) in cs.args.iter().enumerate() {
        let i = pos as u32;
        if let (Some(k), Some(c)) = (arg.own, interface::canonical_key(terms::Term::Param(i))) {
            pairs.push((k, c));
        }
        let size_term = terms::Term::ContainerSize(terms::Place::Param(i));
        if let (Some(k), Some(c)) = (arg.container_size, interface::canonical_key(size_term)) {
            pairs.push((k, c));
        }
    }
    // One relaxation per source, over one layout of the state: a row holds every
    // `hi − lo` the per-pair query would have asked for. The source's own entry
    // is `query_diff`'s `0`, not the row's (a cycle through it can tighten the
    // row entry, which the per-pair query never reads).
    let graph = Graph::of(d);
    let mut out = Dbc::new();
    for &(lo_caller, lo_iface) in &pairs {
        let (row, _) = graph.relax(lo_caller, limits::REL_MAX_HOPS);
        for &(hi_caller, hi_iface) in &pairs {
            if hi_iface == lo_iface {
                continue;
            }
            let c = if hi_caller == lo_caller {
                0
            } else {
                row_bound(&row, hi_caller)
            };
            if c < interval::POS_INF {
                trace::interface_edge(fname, cs.hir_node, hi_iface, lo_iface, c);
                tighten(&mut out, DiffKey::new(hi_iface, lo_iface), c);
            }
        }
    }
    out
}
