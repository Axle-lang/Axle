//! A fact the fixpoint guesses and then verifies: an entry precondition every
//! caller must establish, or a loop invariant the body must re-establish.

use axle_common::limits;

use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::relational::{self, DiffKey, MaxBound};

use super::assumed::Assumed;
use super::fixpoint::Round;
use super::sites::CallSites;
use super::unit::Unit;
use crate::hir_analyses::relational::dataflow::flow::NodeFacts;
use crate::hir_analyses::relational::trace::{self, LoopCheck, Premise};

/// The bound every candidate states: `hi − lo ≤ 0`.
const AT_MOST_ZERO: MaxBound = MaxBound { limit: 0 };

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
    /// The unit this candidate belongs to.
    pub(super) fn unit(&self) -> usize {
        match *self {
            Candidate::Entry { unit, .. } | Candidate::Loop { unit, .. } => unit,
        }
    }

    /// Adds the edge this candidate assumes to its unit's assumptions. An entry
    /// candidate over a term the unit never interned assumes nothing.
    pub(super) fn assume_into(&self, units: &[Unit], assumed: &mut [Assumed]) {
        match *self {
            Candidate::Entry { unit, hi, lo } => {
                let owner = &units[unit];
                let (Some(local_hi), Some(local_lo)) = (owner.local_key(hi), owner.local_key(lo))
                else {
                    return;
                };
                if local_hi != local_lo {
                    let edge = (DiffKey::new(local_hi, local_lo), AT_MOST_ZERO);
                    assumed[unit].entry.push(edge);
                }
            }
            Candidate::Loop {
                unit,
                header,
                hi,
                lo,
            } => {
                let edge = (DiffKey::new(hi, lo), AT_MOST_ZERO);
                assumed[unit].headers[header].push(edge);
            }
        }
    }

    /// Whether `round` re-establishes the candidate where it must hold.
    pub(super) fn holds(&self, units: &[Unit], round: &Round) -> bool {
        match *self {
            // Every caller must guarantee it. Read from the full solve: a call
            // site may legitimately rest on a loop invariant, and both are
            // verified together under the returned set. An unsealed callee has
            // no sites here, so it holds nothing.
            Candidate::Entry { unit, hi, lo } => {
                CallSites::of(units, &units[unit]).all_prove(units, round, hi, lo)
            }
            Candidate::Loop { .. } => self.loop_invariant_holds(units, round),
        }
    }

    /// Induction over iterations, **both** halves required. Base: the relation
    /// holds on first arrival — the entry path, untouched by the back-edge-only
    /// assumption, so it cannot rest on itself. Step: the body re-establishes it
    /// at the back edge.
    fn loop_invariant_holds(&self, units: &[Unit], round: &Round) -> bool {
        let Candidate::Loop {
            unit: index,
            header,
            hi,
            lo,
        } = *self
        else {
            return false;
        };
        let unit = &units[index];
        let Some(solution) = round.solution(index) else {
            return false;
        };
        let on_entry = solution.state_over_entry_path(unit, header);
        let after_body = solution.state_over_back_edges(unit, header);
        let base = Premise::of(proves_at_most_zero(&on_entry, hi, lo));
        let step = Premise::of(proves_at_most_zero(&after_body, hi, lo));
        trace::wp_loop_check(&LoopCheck {
            function: &unit.name,
            header,
            hi,
            lo,
            base,
            step,
        });
        base.holds() && step.holds()
    }
}

/// Whether `state` proves `hi − lo ≤ 0`. An unreached state proves nothing a
/// verification may lean on.
fn proves_at_most_zero(state: &NodeFacts, hi: u32, lo: u32) -> bool {
    let Lifted::Facts(facts) = state else {
        return false;
    };
    relational::query_diff(facts, hi, lo, limits::REL_MAX_HOPS) <= AT_MOST_ZERO.limit
}
