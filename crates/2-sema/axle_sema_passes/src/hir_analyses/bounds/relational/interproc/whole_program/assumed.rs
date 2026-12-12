//! What one round of the fixpoint assumes of each unit, in that unit's own key
//! space: entry edges, edges on arrival at a loop header, and the edges a callee
//! summary establishes at a call site.

use axle_sema_kernel::relational::{DiffKey, MaxBound};

use super::candidate::Candidate;
use super::unit::Unit;

/// One edge `hi − lo ≤ limit` of a unit's key space.
pub(crate) type Edge = (DiffKey, MaxBound);

/// The facts every call site already proves, one list per unit.
pub(super) type GrantedFacts = Vec<Vec<Edge>>;

/// The per-unit assumptions a candidate set produces — what one solve consumes.
#[derive(Clone, Default)]
pub(crate) struct Assumed {
    /// Extra entry edges (an assumed precondition).
    pub(crate) entry: Vec<Edge>,
    /// Per CFG node, edges assumed on arrival (a loop header).
    pub(crate) headers: Vec<Vec<Edge>>,
    /// Per CFG node, edges a callee summary establishes (a call site).
    pub(crate) summaries: Vec<Vec<Edge>>,
}

impl Assumed {
    /// Nothing assumed, sized for `unit`'s nodes.
    pub(super) fn nothing_for(unit: &Unit) -> Assumed {
        let nodes = unit.node_count();
        Assumed {
            entry: Vec::new(),
            headers: vec![Vec::new(); nodes],
            summaries: vec![Vec::new(); nodes],
        }
    }

    /// The same entry and header edges, with `summaries` at the call sites.
    pub(super) fn with_summaries(&self, summaries: Vec<Vec<Edge>>) -> Assumed {
        Assumed {
            entry: self.entry.clone(),
            headers: self.headers.clone(),
            summaries,
        }
    }

    /// Folds the facts every call site grants into the entry seed.
    fn grant(&mut self, granted: &[Edge]) {
        self.entry.extend(granted.iter().copied());
    }
}

/// The candidates a round assumes: those `active` marks.
pub(super) struct Guess<'c> {
    pub(super) candidates: &'c [Candidate],
    pub(super) active: &'c [bool],
}

impl Guess<'_> {
    /// No candidate at all.
    pub(super) fn nothing() -> Guess<'static> {
        Guess {
            candidates: &[],
            active: &[],
        }
    }

    /// Each unit's assumptions under this guess, plus the `granted` facts every
    /// call site already proves.
    ///
    /// The one place granted facts are seeded, so no solve a consumer reads can
    /// miss them. They are sound to assume at a callee's entry with no guess
    /// behind them: each was read off the scouting solve, which assumed nothing,
    /// at every recorded call site of a sealed callee.
    pub(super) fn assumptions(&self, units: &[Unit], granted: &[Vec<Edge>]) -> Vec<Assumed> {
        let mut assumed: Vec<Assumed> = units.iter().map(Assumed::nothing_for).collect();
        let active = self
            .candidates
            .iter()
            .zip(self.active)
            .filter_map(|(candidate, &on)| on.then_some(candidate));
        for candidate in active {
            candidate.assume_into(units, &mut assumed);
        }
        for (unit_assumed, facts) in assumed.iter_mut().zip(granted) {
            unit_assumed.grant(facts);
        }
        assumed
    }
}
