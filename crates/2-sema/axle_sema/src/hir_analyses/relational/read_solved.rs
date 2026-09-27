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

use axle_sema_kernel::bounds::{verdict, Bound, Index, Intervals, Obligation};
use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::interval;
use axle_sema_kernel::relational::{row_bound, tighten, Dbc, DiffKey, Graph};

use crate::hir_analyses::relational::flow::in_state;
use crate::hir_analyses::relational::{
    cfg_types, interface, stores, terms, trace, whole_program, InterfaceFacts, MAX_HOPS,
};

/// Read the elisions, fault discharges and interface facts off a unit's
/// **already solved** state — the whole-program phase produced it under the
/// converged assumptions, so nothing is re-solved here.
pub(super) fn solve(unit: &whole_program::Unit, solved: &whole_program::UnitState) -> SolveOutcome {
    let fname = unit.name.as_str();
    let Some((entry, out)) = solved else {
        // No convergence ⟹ nothing trusted — no elision, and no interface fact
        // for this function's call sites (fail closed).
        trace::no_converge(fname);
        return SolveOutcome::default();
    };
    let scan = &unit.scan;
    // No per-term intervals — see [`stores`]. The proven-non-negative locals
    // reach the solver through the difference store, as the κ0 edges
    // `consume::nonneg_edges` injects at every node.
    let intervals = Intervals::new();

    // At each access, the facts holding are the node's IN-state (the merge of
    // predecessor out-states), before the node's own write.
    let mut elide = HashSet::new();
    for rec in scan.accesses() {
        let Lifted::Facts(d) = in_state(scan, out, entry, rec.node) else {
            trace::bounds_unlifted(fname, rec.seq, rec.node, rec.hir_node);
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
        let v = verdict(&o, stores(&intervals, &d), MAX_HOPS);
        trace::bounds_decision(fname, rec.seq, rec.node, rec.hir_node, &o, v);
        if v.proven() {
            elide.insert(rec.seq);
        }
    }

    // The bridge to `fault_lower` (the get/set idiom): a `recv.get(i)` / `recv.set(i,
    // v)` call is present in the CFG as a `CallSiteRec` with its `HirNodeId` and
    // per-arg keys (recv = arg 0, its `ContainerSize` key `args[0].1`; the index
    // actual = arg 1, its term key `args[1].0`). Where the dataflow proves
    // `0 <= i < ContainerSize(recv)` at the call node, record the node id so
    // `fault_lower` can retarget the fault to the raw access — a proof its
    // syntactic dominating-guard walk cannot reach. A non-get/set call is
    // harmlessly recorded too; `fault_lower` only consumes the id for a resolved
    // bounded accessor.
    //
    // The interface facts (the entry preconditions): at the same call node, the
    // whole set of difference relations the caller proves among the actuals,
    // renamed into the callee's canonical interface key space. The callee's
    // analysis meets these over all its call sites to get what *every* caller
    // guarantees. Harvested here — in the solve `run` already performs — so the
    // forward dataflow is computed once per function, never re-run downstream.
    let mut discharged: HashSet<axle_hir::HirNodeId> = HashSet::new();
    let mut width_fit: HashSet<axle_hir::HirNodeId> = HashSet::new();
    let mut facts: InterfaceFacts = HashMap::new();
    for cs in scan.call_sites() {
        let Lifted::Facts(d) = in_state(scan, out, entry, cs.node) else {
            continue;
        };
        // The get/set bridge: upper `i < ContainerSize(recv)` (`i − cs ≤ −1`) AND
        // lower `i ≥ 0` (`0 − i ≤ 0`). Both proven ⟹ `fault_lower` retargets to
        // the raw access. Present only for a get/set-shaped call (recv = arg 0's
        // `ContainerSize`, index = arg 1's term key).
        if let (Some(recv_cs), Some(k)) = (
            cs.args.first().and_then(|a| a.container_size),
            cs.args.get(1).and_then(|a| a.own),
        ) {
            // The very same obligation an `arr[i]` poses — `0 ≤ i < size` — with
            // the container's logical size standing in for the array length. It
            // is asked through the same solver so the two cannot drift: a
            // `recv.get(i)` and the `arr[i]` next to it in the same body are
            // proven by identical means or by neither.
            let o = Obligation {
                index: Index::plain(k),
                bound: Bound::Key(recv_cs),
            };
            let v = verdict(&o, stores(&intervals, &d), MAX_HOPS);
            trace::fault_discharge(fname, cs.hir_node, v);
            if v.proven() {
                discharged.insert(cs.hir_node);
                // The same verdict, read for its width consequence. The index
                // actual reached its term through `size_ctx`'s width-gated
                // narrowing peel, so `TP >= the size width`; the verdict just
                // added `0 <= X < size <= 2^(w-1) - 1`. Together those say the
                // truncation `X as TP` keeps its operand's value — the witness
                // `width_stamp` writes on the cast. Harvested here because this
                // is the only point at which both halves exist.
                if cs.args.get(1).is_some_and(|a| a.own_via_narrowing_peel) {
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
pub(super) struct SolveOutcome {
    /// Access sequence numbers whose bounds check the dataflow discharged.
    pub(super) elide: HashSet<usize>,
    /// Call nodes proven `0 <= i < ContainerSize(recv)`.
    pub(super) discharged: HashSet<axle_hir::HirNodeId>,
    /// The subset of `discharged` whose index actual was a width-gated
    /// narrowing cast, so the truncation is value-preserving.
    pub(super) width_fit: HashSet<axle_hir::HirNodeId>,
    /// What this unit's call sites prove about their actuals.
    pub(super) facts: InterfaceFacts,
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
        let (row, _) = graph.relax(lo_caller, MAX_HOPS);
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
