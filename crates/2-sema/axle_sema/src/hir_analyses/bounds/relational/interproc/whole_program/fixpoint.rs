//! The greatest-fixpoint driver: solve every unit under the active candidate
//! set, drop what a round refutes, re-solve, until a round removes nothing. The
//! candidate shapes, the proposal and the call-site reading live in the sibling
//! modules; this file runs the guess-and-verify over them.

use std::collections::{HashMap, HashSet};

use axle_common::limits;
use axle_hir::{FunctionId, LocalId};

use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::dataflow::{
    assume_verify_loop_invariants, in_state, in_state_from, EdgeKind,
};
use axle_sema_kernel::relational::{query_diff, Dbc, DiffKey, MaxBound};

use super::keys::{exit_summary, instantiate, local_key};
use super::propose::propose;
use super::sites::{add_granted, call_sites_of, granted_entry_facts, site_proves};
use crate::hir_analyses::relational::container::grow;
use crate::hir_analyses::relational::dataflow::flow::{solve_unit, NodeFacts, SolveInputs};
use crate::hir_analyses::relational::graph::cfg::Cfg;
use crate::hir_analyses::relational::interproc::sealed_callees::SealedCallees;
use crate::hir_analyses::relational::invariant;
use crate::hir_analyses::relational::methods::MethodTable;
use crate::hir_analyses::relational::trace::{self, LoopCheck, Premise};

/// Whether a unit's callers are all recorded — the gate an entry fact is
/// concluded behind.
///
/// Three states, not a `bool`: the unit is built before [`refine`] has asked
/// [`SealedCallees`] once for the whole solve, so a bare `false` would be
/// indistinguishable from a decided "not sealed". Reading is fail-closed — only
/// [`Self::Sealed`] yields call sites — so an [`Self::Undecided`] unit is treated
/// exactly as [`Self::Open`] one, never as sealed by omission.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum SealState {
    /// [`refine`] has not yet consulted [`SealedCallees`] for this unit.
    #[default]
    Undecided,
    /// Every call into this function is recorded by some unit of the solve.
    Sealed,
    /// A caller exists that no unit records (a value call, an override, an
    /// export); no entry fact may be concluded from the recorded sites alone.
    Open,
}

impl SealState {
    /// Whether the recorded call sites may be read as *every* call.
    pub(crate) fn is_sealed(self) -> bool {
        matches!(self, SealState::Sealed)
    }
}

/// One function's prepared analysis inputs, built once and re-solved each round.
pub(crate) struct Unit<'a> {
    pub(crate) fid: FunctionId,
    pub(crate) name: String,
    pub(crate) scan: Cfg<'a>,
    pub(crate) nonneg: HashSet<LocalId>,
    pub(crate) inv: Vec<invariant::InvEdge>,
    pub(crate) param_count: usize,
    /// Every call into this function is one the units record, so an entry fact may
    /// be concluded from [`super::sites::call_sites_of`]. [`SealState::Undecided`]
    /// until [`refine`] asks [`SealedCallees`] once for the whole solve; an
    /// undecided or open unit has no sites.
    pub(crate) sealed: SealState,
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
pub(crate) type UnitState = Option<(Dbc, Vec<NodeFacts>)>;

/// A candidate fact, addressed by the unit it belongs to.
#[derive(Clone, Copy, Debug)]
pub(super) enum Candidate {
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

/// Build each unit's assumptions from the active candidate mask, plus the
/// `granted` facts every call site already proves.
///
/// The one place granted facts are seeded, so no solve a consumer reads can
/// miss them. They are sound to assume at a callee's entry with no guess behind
/// them: each was read off the scouting solve, which assumed nothing, at every
/// recorded call site of a sealed callee.
fn assumptions_for(
    units: &[Unit],
    candidates: &[Candidate],
    active: &[bool],
    granted: &[Vec<(DiffKey, MaxBound)>],
) -> Vec<Assumed> {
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
                    out[unit]
                        .entry
                        .push((DiffKey::new(h, l), MaxBound { limit: 0 }));
                }
            }
            Candidate::Loop {
                unit,
                header,
                hi,
                lo,
            } => out[unit].headers[header].push((DiffKey::new(hi, lo), MaxBound { limit: 0 })),
        }
    }
    add_granted(&mut out, granted);
    out
}

/// The state arriving at `header` over its back edges only — what the body
/// re-establishes, as opposed to what the entry path supplies.
fn back_edge_state(unit: &Unit, out: &[NodeFacts], header: usize) -> NodeFacts {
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
fn entry_path_state(unit: &Unit, out: &[NodeFacts], entry: &Dbc, header: usize) -> NodeFacts {
    in_state_from(
        unit.scan.preds(),
        out,
        &Lifted::Facts(entry.clone()),
        header,
        EdgeKind::Entry,
    )
}

/// The state entering `node` — the meet of its predecessors' out-states.
pub(super) fn in_state_of(unit: &Unit, out: &[NodeFacts], entry: &Dbc, node: usize) -> NodeFacts {
    in_state(unit.scan.preds(), out, &Lifted::Facts(entry.clone()), node)
}

/// One round's solved states — one per unit, one flavour.
///
/// A single solve suffices because a loop invariant is assumed on its **back
/// edges only** ([`crate::hir_analyses::relational::dataflow::flow::meet_at`]). The entry
/// path is therefore never contaminated by the guess, so the base case can be
/// read straight off the same states as the inductive step — and, crucially, a
/// *nested* loop's base case can still use the enclosing loop's invariant, which
/// a "solve with no loop assumptions at all" flavour would have thrown away.
pub(super) struct Round {
    pub(super) states: Vec<UnitState>,
}

/// One plain solve per unit — the cheap reading proposal runs off.
fn scout(
    units: &mut [Unit],
    assumed: &[Assumed],
    helpers: &HashMap<FunctionId, grow::GrowHelper>,
    table: &MethodTable,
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
    table: &MethodTable,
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
        // together under the returned set. An unsealed callee has no sites here,
        // so it holds nothing.
        Candidate::Entry { unit, hi, lo } => {
            let sites = call_sites_of(units, &units[unit]);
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
            let base = Premise::of(matches!(
                entry_path_state(&units[unit], states, entry, header),
                Lifted::Facts(ref d) if query_diff(d, hi, lo, limits::REL_MAX_HOPS) <= 0
            ));
            let step = Premise::of(matches!(
                back_edge_state(&units[unit], states, header),
                Lifted::Facts(ref d) if query_diff(d, hi, lo, limits::REL_MAX_HOPS) <= 0
            ));
            trace::wp_loop_check(&LoopCheck {
                function: &units[unit].name,
                header,
                hi,
                lo,
                base,
                step,
            });
            base.holds() && step.holds()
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
    table: &MethodTable,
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
    table: &MethodTable,
    sealed: &SealedCallees,
) -> (Vec<UnitState>, usize) {
    for unit in units.iter_mut() {
        unit.sealed = if sealed.permits(unit.fid) {
            SealState::Sealed
        } else {
            SealState::Open
        };
    }
    let none: Vec<Assumed> = assumptions_for(units, &[], &[], &[]);
    let Some(scouting) = scout(units, &none, helpers, table) else {
        return (units.iter().map(|_| None).collect(), 0);
    };
    // What every call site already guarantees, with no guess at all — true, so no
    // candidate, but they must be *seeded* or a callee's own solve never learns them.
    // The usual case is `0 <= n`, which a bounded access needs where the upper alone cannot.
    let granted = granted_entry_facts(units, &scouting);
    let candidates = propose(units, &scouting);
    if candidates.is_empty() {
        return without_candidates(units, scouting, &granted, helpers, table);
    }
    trace::wp_candidates(candidates.len());
    if candidates.len() > limits::REL_MAX_WP_CANDIDATES {
        trace::wp_over_budget(candidates.len());
        return without_candidates(units, scouting, &granted, helpers, table);
    }

    // Each non-final round drops a candidate, so `candidates + 1` rounds suffice — less
    // silently discards a still-settling set. The candidate budget bounds the cost;
    // capping the rounds below what termination needs only throws away paid work.
    let outcome =
        assume_verify_loop_invariants(candidates.len(), candidates.len() as u32 + 1, |active| {
            let assumed = assumptions_for(units, &candidates, active, &granted);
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
        return without_candidates(units, scouting, &granted, helpers, table);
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
    let assumed = assumptions_for(units, &candidates, &outcome.active, &granted);
    let kept = outcome.active.iter().filter(|&&a| a).count();
    match run_round(units, &assumed, helpers, table) {
        Some(round) => (round.states, kept),
        None => without_candidates(units, scouting, &granted, helpers, table),
    }
}

/// The states of a program whose candidate set verified nothing: the scouting
/// solve, seeded with what every call site already guarantees.
///
/// Scouting ran with nothing assumed, so it is the answer outright when there is
/// nothing to seed — a program that gains nothing pays no further solve. A
/// seeded re-solve that does not converge falls back to the unseeded states,
/// which are sound and merely weaker.
fn without_candidates(
    units: &mut [Unit],
    scouting: Round,
    granted: &[Vec<(DiffKey, MaxBound)>],
    helpers: &HashMap<FunctionId, grow::GrowHelper>,
    table: &MethodTable,
) -> (Vec<UnitState>, usize) {
    if granted.iter().all(Vec::is_empty) {
        return (scouting.states, 0);
    }
    let seeded = assumptions_for(units, &[], &[], granted);
    match scout(units, &seeded, helpers, table) {
        Some(round) => (round.states, 0),
        None => (scouting.states, 0),
    }
}
