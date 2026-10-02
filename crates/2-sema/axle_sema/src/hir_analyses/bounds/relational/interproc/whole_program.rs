//! The whole-program fixpoint — the facts that hold *because they hold*: a loop
//! invariant and an entry precondition that are mutually inductive, neither
//! provable first.
//!
//! ## Why neither half proves alone
//!
//! A container filled through a helper is the canonical instance: the caller
//! maintains `n ≤ v.size()` only because the helper leaves `n < v.size()` at its
//! exit, which it proves only under its own entry precondition `n ≤ v.size()`,
//! which the call site establishes only under the caller's loop invariant. No
//! partial engine reaches it — a summary tier without entry preconditions proves
//! nothing at that exit, an entry-precondition tier without the loop invariant
//! never discharges the site — so both are assumed at once.
//!
//! ## The guess-and-verify
//!
//! Start with every candidate active (the optimistic guess), then repeatedly drop
//! the ones a round refutes until a round removes nothing — the kernel's
//! [`assume_verify_loop_invariants`] driver, a greatest fixpoint over the
//! candidate set. Each round re-solves the per-function constraints under the
//! surviving candidates and retracts any a counterexample at the site, the exit
//! or the loop head contradicts.
//!
//! ## Shape and soundness
//!
//! The relation lives on opaque keys (the difference-bound domain's vocabulary),
//! so a candidate is a key pair plus an offset, not a typed value; one that
//! survives the rounds is a fact every participating function may rely on — its
//! loop invariant at the head, its exit bound at the return. The rounds are
//! bounded by a work budget; exceeding it drops the remaining candidates rather
//! than approximating. Everything fails closed: the worst outcome is that no
//! candidate survives and the ordinary per-function solve stands — a guess never
//! confirmed is dropped, never assumed. Submodules: [`keys`], [`propose`],
//! [`sites`].

mod keys;
mod propose;
mod sites;

use std::collections::{HashMap, HashSet};

use axle_common::limits;
use axle_hir::{FunctionId, LocalId};

use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::dataflow::{
    assume_verify_loop_invariants, in_state, in_state_from, EdgeKind,
};
use axle_sema_kernel::relational::{query_diff, Dbc, DiffKey, MaxBound};

use crate::hir_analyses::relational::cfg::Cfg;
use crate::hir_analyses::relational::flow::{solve_unit, SolveInputs};
use crate::hir_analyses::relational::{grow, invariant, trace, St, MAX_HOPS};
use keys::{exit_summary, instantiate, local_key};
use propose::propose;
use sites::{add_granted, call_sites_of, granted_entry_facts, site_proves};

/// One function's prepared analysis inputs, built once and re-solved each round.
pub(crate) struct Unit<'a> {
    pub(crate) fid: FunctionId,
    pub(crate) name: String,
    pub(crate) scan: Cfg<'a>,
    pub(crate) nonneg: HashSet<LocalId>,
    pub(crate) inv: Vec<invariant::InvEdge>,
    pub(crate) param_count: usize,
}

/// The per-unit assumptions a candidate set produces, in each function's own key
/// space — what [`solve_unit`] consumes.
#[derive(Clone, Default)]
pub(crate) struct Assumed {
    /// Extra entry edges (an assumed precondition).
    pub(crate) entry: Vec<(DiffKey, MaxBound)>,
    /// Per CFG node, edges assumed on arrival (a loop header).
    pub(crate) headers: Vec<Vec<(DiffKey, MaxBound)>>,
    /// Per CFG node, edges a callee summary establishes (a call site).
    pub(crate) summaries: Vec<Vec<(DiffKey, MaxBound)>>,
}

/// A unit's converged state: its entry seed and per-node out-states, or `None`
/// when its solve did not converge (nothing is trusted then).
pub(crate) type UnitState = Option<(Dbc, Vec<St>)>;

/// A candidate fact, addressed by the unit it belongs to.
#[derive(Clone, Copy, Debug)]
enum Candidate {
    /// `hi − lo ≤ 0` over `unit`'s **canonical interface** keys, assumable at its
    /// entry because every caller establishes it.
    Entry { unit: usize, hi: u32, lo: u32 },
    /// `hi − lo ≤ 0` over `unit`'s **local** keys, assumable on arrival at
    /// `header` because the body re-establishes it each iteration.
    Loop {
        unit: usize,
        header: usize,
        hi: u32,
        lo: u32,
    },
}

impl Candidate {
    /// The unit this candidate belongs to — for reporting it against a name.
    fn unit(&self) -> usize {
        match *self {
            Candidate::Entry { unit, .. } | Candidate::Loop { unit, .. } => unit,
        }
    }
}

/// Build each unit's assumptions from the active candidate mask.
fn assumptions_for(units: &[Unit], candidates: &[Candidate], active: &[bool]) -> Vec<Assumed> {
    let mut out: Vec<Assumed> = units
        .iter()
        .map(|u| Assumed {
            entry: Vec::new(),
            headers: vec![Vec::new(); u.scan.preds().len()],
            summaries: vec![Vec::new(); u.scan.preds().len()],
        })
        .collect();
    for (c, _) in candidates.iter().zip(active).filter(|(_, &on)| on) {
        match *c {
            Candidate::Entry { unit, hi, lo } => {
                let (Some(h), Some(l)) = (local_key(&units[unit], hi), local_key(&units[unit], lo))
                else {
                    continue;
                };
                if h != l {
                    out[unit].entry.push((DiffKey::new(h, l), MaxBound(0)));
                }
            }
            Candidate::Loop {
                unit,
                header,
                hi,
                lo,
            } => out[unit].headers[header].push((DiffKey::new(hi, lo), MaxBound(0))),
        }
    }
    out
}

/// The state arriving at `header` over its back edges only — what the body
/// re-establishes, as opposed to what the entry path supplies.
fn back_edge_state(unit: &Unit, out: &[St], header: usize) -> St {
    in_state_from(
        unit.scan.preds(),
        out,
        &Lifted::Unreached,
        header,
        EdgeKind::Back,
    )
}

/// The state arriving at `header` from everywhere *except* its back edges — the
/// loop's entry path, which supplies the induction's base case.
fn entry_path_state(unit: &Unit, out: &[St], entry: &Dbc, header: usize) -> St {
    in_state_from(
        unit.scan.preds(),
        out,
        &Lifted::Facts(entry.clone()),
        header,
        EdgeKind::Entry,
    )
}

/// The state entering `node` — the meet of its predecessors' out-states.
fn in_state_of(unit: &Unit, out: &[St], entry: &Dbc, node: usize) -> St {
    in_state(unit.scan.preds(), out, &Lifted::Facts(entry.clone()), node)
}

/// One round's solved states — one per unit, one flavour.
///
/// A single solve suffices because a loop invariant is assumed on its **back
/// edges only** ([`crate::hir_analyses::relational::flow::meet_at`]). The entry
/// path is therefore never contaminated by the guess, so the base case can be
/// read straight off the same states as the inductive step — and, crucially, a
/// *nested* loop's base case can still use the enclosing loop's invariant, which
/// a "solve with no loop assumptions at all" flavour would have thrown away.
struct Round {
    states: Vec<UnitState>,
}

/// One plain solve per unit — the cheap reading proposal runs off.
fn scout(
    units: &mut [Unit],
    assumed: &[Assumed],
    helpers: &HashMap<FunctionId, grow::GrowHelper>,
    table: &grow::MethodTable,
) -> Option<Round> {
    let mut states = Vec::with_capacity(units.len());
    for (i, unit) in units.iter_mut().enumerate() {
        states.push(Some(solve_unit(SolveInputs {
            scan: &mut unit.scan,
            nonneg: &unit.nonneg,
            inv: &unit.inv,
            helpers,
            table,
            assumed: &assumed[i],
        })?));
    }
    Some(Round { states })
}

/// Solve every unit under `assumed`, derive the exit summaries, then solve again
/// with those summaries instantiated at the call sites.
///
/// Two passes rather than an inner fixpoint: a summary derived from a
/// less-informed solve is *weaker*, never stronger, so a deeper call chain costs
/// precision and never soundness. One pass would give a caller no summary at all.
fn run_round(
    units: &mut [Unit],
    assumed: &[Assumed],
    helpers: &HashMap<FunctionId, grow::GrowHelper>,
    table: &grow::MethodTable,
) -> Option<Round> {
    let mut seed = Vec::with_capacity(units.len());
    for (i, unit) in units.iter_mut().enumerate() {
        seed.push(solve_unit(SolveInputs {
            scan: &mut unit.scan,
            nonneg: &unit.nonneg,
            inv: &unit.inv,
            helpers,
            table,
            assumed: &assumed[i],
        })?);
    }
    let summaries: HashMap<FunctionId, Dbc> = units
        .iter()
        .zip(&seed)
        .map(|(u, (_, out))| (u.fid, exit_summary(u, out)))
        .collect();

    let mut states = Vec::with_capacity(units.len());
    for (i, unit) in units.iter_mut().enumerate() {
        let node_count = unit.scan.preds().len();
        let with_summaries = Assumed {
            entry: assumed[i].entry.clone(),
            headers: assumed[i].headers.clone(),
            summaries: instantiate(unit, &summaries, node_count),
        };
        states.push(Some(solve_unit(SolveInputs {
            scan: &mut unit.scan,
            nonneg: &unit.nonneg,
            inv: &unit.inv,
            helpers,
            table,
            assumed: &with_summaries,
        })?));
    }
    Some(Round { states })
}

/// Is `c` re-established where it must be?
fn holds(units: &[Unit], round: &Round, c: &Candidate) -> bool {
    match *c {
        // Every caller must guarantee it. Read from the full solve: a call site
        // may legitimately rest on a loop invariant, and both are verified
        // together under the returned set.
        Candidate::Entry { unit, hi, lo } => {
            let sites = call_sites_of(units, units[unit].fid, units[unit].param_count);
            !sites.is_empty() && sites.iter().all(|s| site_proves(units, round, s, hi, lo))
        }
        // Induction over iterations, **both** halves required. Base: it holds on first
        // arrival — the entry path, untouched by the back-edge-only assumption, so this
        // cannot rest on itself. Step: the body re-establishes it at the back edge.
        Candidate::Loop {
            unit,
            header,
            hi,
            lo,
        } => {
            let Some((entry, states)) = &round.states[unit] else {
                return false;
            };
            let base_holds = matches!(
                entry_path_state(&units[unit], states, entry, header),
                Lifted::Facts(ref d) if query_diff(d, hi, lo, MAX_HOPS) <= 0
            );
            let step_holds = matches!(
                back_edge_state(&units[unit], states, header),
                Lifted::Facts(ref d) if query_diff(d, hi, lo, MAX_HOPS) <= 0
            );
            trace::wp_loop_check(&units[unit].name, header, hi, lo, base_holds, step_holds);
            base_holds && step_holds
        }
    }
}

/// Solve each unit once with **nothing assumed** — the ordinary per-function
/// analysis, for units that take no part in the whole-program fixpoint — and
/// hand its state to `read` before solving the next.
///
/// Nothing but the unit itself reads a state solved alone, so no two units'
/// states need to be held at once: each is read and dropped. `None` as soon as
/// one unit does not converge, which a caller reads exactly as a failed scouting
/// round — every unit unconverged, nothing trusted.
pub(crate) fn solve_each_alone<T>(
    units: &mut [Unit],
    helpers: &HashMap<FunctionId, grow::GrowHelper>,
    table: &grow::MethodTable,
    mut read: impl FnMut(&Unit, &UnitState) -> T,
) -> Option<Vec<T>> {
    let mut read_out = Vec::with_capacity(units.len());
    for unit in units.iter_mut() {
        let nodes = unit.scan.preds().len();
        let none = Assumed {
            entry: Vec::new(),
            headers: vec![Vec::new(); nodes],
            summaries: vec![Vec::new(); nodes],
        };
        let state = solve_unit(SolveInputs {
            scan: &mut unit.scan,
            nonneg: &unit.nonneg,
            inv: &unit.inv,
            helpers,
            table,
            assumed: &none,
        })?;
        read_out.push(read(unit, &Some(state)));
    }
    Some(read_out)
}

/// Refine the whole-program candidate set to its greatest self-supporting subset,
/// returning each unit's states **solved under the surviving assumptions**, and
/// how many candidates survived.
///
/// The states come back rather than the assumptions because that is what every
/// consumer reads, and returning them means the caller never re-solves. A
/// program that proposes nothing — or more than the budget allows — would
/// otherwise pay a whole extra solve per function just to learn it gains
/// nothing; here the scouting solve *is* the answer.
pub(crate) fn refine(
    units: &mut [Unit],
    helpers: &HashMap<FunctionId, grow::GrowHelper>,
    table: &grow::MethodTable,
) -> (Vec<UnitState>, usize) {
    let none: Vec<Assumed> = assumptions_for(units, &[], &[]);
    let Some(scouting) = scout(units, &none, helpers, table) else {
        return (units.iter().map(|_| None).collect(), 0);
    };
    let nothing = || (scouting.states.clone(), 0);
    // What every call site already guarantees, with no guess at all — true, so no
    // candidate, but they must be *seeded* or a callee's own solve never learns them.
    // The usual case is `0 <= n`, which a bounded access needs where the upper alone cannot.
    let granted = granted_entry_facts(units, &scouting);
    let candidates = propose(units, &scouting);
    if candidates.is_empty() {
        return nothing();
    }
    trace::wp_candidates(candidates.len());
    if candidates.len() > limits::REL_MAX_WP_CANDIDATES {
        trace::wp_over_budget(candidates.len());
        return nothing();
    }

    // Each non-final round drops a candidate, so `candidates + 1` rounds suffice — less
    // silently discards a still-settling set. The candidate budget bounds the cost;
    // capping the rounds below what termination needs only throws away paid work.
    let outcome =
        assume_verify_loop_invariants(candidates.len(), candidates.len() as u32 + 1, |active| {
            let mut assumed = assumptions_for(units, &candidates, active);
            add_granted(&mut assumed, &granted);
            let round = run_round(units, &assumed, helpers, table)?;
            Some(
                candidates
                    .iter()
                    .zip(active)
                    .map(|(c, &on)| on && holds(units, &round, c))
                    .collect(),
            )
        });
    if !outcome.converged || !outcome.any() {
        trace::wp_verified(0, outcome.rounds);
        return nothing();
    }
    for (c, _) in candidates.iter().zip(&outcome.active).filter(|(_, &a)| a) {
        trace::wp_survivor(&units[c.unit()].name, c);
    }
    trace::wp_verified(
        outcome.active.iter().filter(|&&a| a).count(),
        outcome.rounds,
    );
    // Re-solve once under exactly the surviving set — the states every consumer
    // reads must be the ones those assumptions produce.
    let assumed = assumptions_for(units, &candidates, &outcome.active);
    let kept = outcome.active.iter().filter(|&&a| a).count();
    match run_round(units, &assumed, helpers, table) {
        Some(round) => (round.states, kept),
        None => nothing(),
    }
}
