//! The greatest-fixpoint driver: solve every unit under the active candidate
//! set, drop what a round refutes, re-solve, until a round removes nothing.
//!
//! The units ([`super::unit`]), what a round assumes ([`super::assumed`]), the
//! candidates ([`super::candidate`]), the proposal and the call-site reading live
//! in the sibling modules; this file runs the guess-and-verify over them.

use std::collections::HashMap;

use axle_common::limits;
use axle_hir_core::ids::FunctionId;

use axle_sema_kernel::dataflow;
use axle_sema_kernel::relational::Dbc;

use super::assumed::{Assumed, Edge, Guess};
use super::candidate::Candidate;
use super::unit::{SealState, SolveContext, Unit, UnitSolution, UnitState};
use crate::hir_analyses::relational::interproc::sealed_callees::SealedCallees;
use crate::hir_analyses::relational::trace;

/// The states the fixpoint hands back, and how many candidates survived.
pub(crate) type Refined = (Vec<UnitState>, usize);

/// One round's solved states — one per unit, one flavour.
///
/// A single solve suffices because a loop invariant is assumed on its **back
/// edges only** ([`crate::hir_analyses::relational::dataflow::flow::meet_at`]).
/// The entry path is therefore never contaminated by the guess, so the base case
/// can be read straight off the same states as the inductive step — and, crucially,
/// a *nested* loop's base case can still use the enclosing loop's invariant, which
/// a "solve with no loop assumptions at all" flavour would have thrown away.
pub(super) struct Round {
    pub(super) states: Vec<UnitState>,
}

/// A round together with the active mask it was solved under.
struct SolvedRound {
    active: Vec<bool>,
    round: Round,
}

impl Round {
    /// The solution of the unit at `index`, or `None` when its solve did not
    /// converge.
    pub(super) fn solution(&self, index: usize) -> Option<&UnitSolution> {
        self.states[index].as_ref()
    }
}

impl SolveContext<'_> {
    /// Refines the whole-program candidate set to its greatest self-supporting
    /// subset, returning each unit's states **solved under the surviving
    /// assumptions**, and how many candidates survived.
    ///
    /// The states come back rather than the assumptions because that is what
    /// every consumer reads, and returning them means the caller never re-solves.
    /// A program that proposes nothing — or more than the budget allows — would
    /// otherwise pay a whole extra solve per function just to learn it gains
    /// nothing; here the scouting solve *is* the answer.
    pub(crate) fn refine(self, units: &mut [Unit], sealed: &SealedCallees) -> Refined {
        for unit in units.iter_mut() {
            unit.sealed = match sealed.permits(unit.fid) {
                true => SealState::Sealed,
                false => SealState::Open,
            };
        }
        let nothing = Guess::nothing().assumptions(units, &[]);
        let Some(scouting) = self.scout(units, &nothing) else {
            return (units.iter().map(|_| None).collect(), 0);
        };
        // What every call site already guarantees, with no guess at all — true,
        // so no candidate, but it must be *seeded* or a callee's own solve never
        // learns it. The usual case is `0 <= n`, which a bounded access needs
        // where the upper half alone cannot.
        let granted = scouting.granted_entry_facts(units);
        let candidates = scouting.propose(units);
        if candidates.is_empty() {
            return self.without_candidates(units, scouting, &granted);
        }
        trace::wp_candidates(candidates.len());
        if candidates.len() > limits::REL_MAX_WP_CANDIDATES {
            trace::wp_over_budget(candidates.len());
            return self.without_candidates(units, scouting, &granted);
        }
        match self.verify(units, &candidates, &granted) {
            Some(refined) => refined,
            None => self.without_candidates(units, scouting, &granted),
        }
    }

    /// Solves each unit once with **nothing assumed** — the ordinary
    /// per-function analysis, for units that take no part in the whole-program
    /// fixpoint — and hands its state to `read` before solving the next.
    ///
    /// Nothing but the unit itself reads a state solved alone, so no two units'
    /// states need to be held at once: each is read and dropped. `None` as soon
    /// as one unit does not converge, which a caller reads exactly as a failed
    /// scouting round — every unit unconverged, nothing trusted.
    pub(crate) fn solve_each_alone<T>(
        self,
        units: &mut [Unit],
        mut read: impl FnMut(&Unit, &UnitState) -> T,
    ) -> Option<Vec<T>> {
        let mut read_out = Vec::with_capacity(units.len());
        for unit in units.iter_mut() {
            let nothing = Assumed::nothing_for(unit);
            let solution = unit.solve(self, &nothing)?;
            read_out.push(read(unit, &Some(solution)));
        }
        Some(read_out)
    }

    /// Drops the candidates a round refutes until a round drops none, then
    /// re-solves once under exactly the survivors. `None` when nothing survives,
    /// the rounds do not settle, or the last solve does not converge.
    fn verify(
        self,
        units: &mut [Unit],
        candidates: &[Candidate],
        granted: &[Vec<Edge>],
    ) -> Option<Refined> {
        // Each non-final round drops a candidate, so `candidates + 1` rounds
        // suffice — fewer silently discards a still-settling set. The candidate
        // budget bounds the cost; capping the rounds below what termination
        // needs only throws away paid work.
        let round_cap = u32::try_from(candidates.len())
            .unwrap_or(u32::MAX)
            .saturating_add(1);
        let mut last_solved: Option<SolvedRound> = None;
        let outcome =
            dataflow::assume_verify_loop_invariants(candidates.len(), round_cap, |active| {
                let assumed = Guess { candidates, active }.assumptions(units, granted);
                let round = self.run_round(units, &assumed)?;
                let still_holding = candidates
                    .iter()
                    .zip(active)
                    .map(|(candidate, &on)| on && candidate.holds(units, &round))
                    .collect();
                last_solved = Some(SolvedRound {
                    active: active.to_vec(),
                    round,
                });
                Some(still_holding)
            });
        if !outcome.converged || !outcome.any() {
            trace::wp_verified(0, outcome.rounds);
            return None;
        }

        let survivors: Vec<&Candidate> = candidates
            .iter()
            .zip(&outcome.active)
            .filter_map(|(candidate, &on)| on.then_some(candidate))
            .collect();
        for survivor in &survivors {
            trace::wp_survivor(&units[survivor.unit()].name, survivor);
        }
        trace::wp_verified(survivors.len(), outcome.rounds);

        // The states every consumer reads must be the ones the surviving
        // assumptions produce. The loop stops on a round that dropped nothing, so
        // that round was already solved under exactly the survivors.
        if let Some(solved) = last_solved.filter(|solved| solved.active == outcome.active) {
            return Some((solved.round.states, survivors.len()));
        }
        let assumed = Guess {
            candidates,
            active: &outcome.active,
        }
        .assumptions(units, granted);
        let round = self.run_round(units, &assumed)?;
        Some((round.states, survivors.len()))
    }

    /// The states of a program whose candidate set verified nothing: the
    /// scouting solve, seeded with what every call site already guarantees.
    ///
    /// Scouting ran with nothing assumed, so it is the answer outright when there
    /// is nothing to seed — a program that gains nothing pays no further solve. A
    /// seeded re-solve that does not converge falls back to the unseeded states,
    /// which are sound and merely weaker.
    fn without_candidates(
        self,
        units: &mut [Unit],
        scouting: Round,
        granted: &[Vec<Edge>],
    ) -> Refined {
        if granted.iter().all(Vec::is_empty) {
            return (scouting.states, 0);
        }
        let seeded = Guess::nothing().assumptions(units, granted);
        match self.scout(units, &seeded) {
            Some(round) => (round.states, 0),
            None => (scouting.states, 0),
        }
    }

    /// One plain solve per unit — the cheap reading proposal runs off.
    fn scout(self, units: &mut [Unit], assumed: &[Assumed]) -> Option<Round> {
        let states = units
            .iter_mut()
            .zip(assumed)
            .map(|(unit, unit_assumed)| unit.solve(self, unit_assumed).map(Some))
            .collect::<Option<Vec<UnitState>>>()?;
        Some(Round { states })
    }

    /// Solves every unit under `assumed`, derives the exit summaries, then
    /// solves again with those summaries instantiated at the call sites.
    ///
    /// Two passes rather than an inner fixpoint: a summary derived from a
    /// less-informed solve is *weaker*, never stronger, so a deeper call chain
    /// costs precision and never soundness. One pass would give a caller no
    /// summary at all.
    fn run_round(self, units: &mut [Unit], assumed: &[Assumed]) -> Option<Round> {
        let first_pass = units
            .iter_mut()
            .zip(assumed)
            .map(|(unit, unit_assumed)| unit.solve(self, unit_assumed))
            .collect::<Option<Vec<UnitSolution>>>()?;
        let summaries: HashMap<FunctionId, Dbc> = units
            .iter()
            .zip(&first_pass)
            .map(|(unit, solution)| (unit.fid, unit.exit_summary(&solution.out)))
            .collect();

        let states = units
            .iter_mut()
            .zip(assumed)
            .map(|(unit, unit_assumed)| {
                let at_call_sites = unit.summaries_at_call_sites(&summaries, unit.node_count());
                let with_summaries = unit_assumed.with_summaries(at_call_sites);
                unit.solve(self, &with_summaries).map(Some)
            })
            .collect::<Option<Vec<UnitState>>>()?;
        Some(Round { states })
    }
}
