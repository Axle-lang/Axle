//! Call sites, seen from the callee's side.
//!
//! An interprocedural fact is discharged *at the call sites*, so this module owns
//! finding them, mapping the callee's canonical interface keys onto each
//! caller's own, and reading what a caller proves there. It also collects the
//! facts **every** site already proves — those need no candidate and no round,
//! but they must still be seeded, or a callee never learns the bound its callers
//! established.

use std::collections::HashMap;

use axle_common::limits;

use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::interval::POS_INF;
use axle_sema_kernel::relational::{self, Dbc, DiffKey, MaxBound, SENTINEL_KEY};

use super::assumed::GrantedFacts;
use super::fixpoint::Round;
use super::unit::Unit;
use crate::hir_analyses::relational::interproc::interface;

/// The recorded call sites of one callee, each with what it binds the callee's
/// canonical interface keys to.
pub(super) struct CallSites {
    sites: Vec<SiteRef>,
}

/// One call site, seen from the callee.
struct SiteRef {
    /// The calling unit.
    caller: usize,
    /// The CFG node the call sits in, in the caller.
    node: usize,
    /// Canonical interface key → the caller's key for the actual.
    caller_keys: HashMap<u32, u32>,
    /// Canonical parameter key → the integer literal the site passes for it.
    literals: HashMap<u32, i128>,
}

/// What a call site binds one canonical interface key to.
#[derive(Debug, Clone, Copy)]
enum SiteOperand {
    /// A term the caller keeps a key for: its relations live in the caller's state.
    Key(u32),
    /// An integer literal: the formal is this value at every entry through the
    /// site, and relates to a key as that key relates to κ0.
    Literal(i128),
}

impl CallSites {
    /// The recorded sites of `callee`, or none when it is not [`Unit::sealed`]: a
    /// list known to miss a caller must not read as "every caller proves it", and
    /// an empty list is the shape every consumer already treats as "no fact".
    pub(super) fn of(units: &[Unit], callee: &Unit) -> CallSites {
        if !callee.sealed.is_sealed() {
            return CallSites { sites: Vec::new() };
        }
        let canonical_bound = interface::canonical_key_bound(callee.param_count);
        let mut sites = Vec::new();
        for (caller, unit) in units.iter().enumerate() {
            let calls = unit
                .scan
                .call_sites()
                .iter()
                .filter(|c| c.callee == callee.fid);
            for call in calls {
                let caller_keys = (0..canonical_bound)
                    .filter_map(|c| call.caller_key(c).map(|key| (c, key)))
                    .collect();
                let literals = (0..canonical_bound)
                    .filter_map(|c| call.literal_for(c).map(|value| (c, value)))
                    .collect();
                sites.push(SiteRef {
                    caller,
                    node: call.node,
                    caller_keys,
                    literals,
                });
            }
        }
        CallSites { sites }
    }

    /// Whether the callee has no site to read a fact from.
    pub(super) fn is_empty(&self) -> bool {
        self.sites.is_empty()
    }

    /// Whether there is a site and every one proves `hi − lo ≤ 0`.
    pub(super) fn all_prove(&self, units: &[Unit], round: &Round, hi: u32, lo: u32) -> bool {
        !self.sites.is_empty()
            && self
                .sites
                .iter()
                .all(|site| site.bound(units, round, hi, lo).is_some_and(|c| c <= 0))
    }

    /// The bound `hi − lo ≤ c` that **every** site guarantees, with the loosest
    /// `c` any site leaves — or `None` when some site relates the pair only above
    /// zero or not at all.
    ///
    /// The exact `c`, not a flattened `0`: a caller under `while (n > 0)` proves
    /// `0 − n ≤ −1`, and an entry fact stored as `≤ 0` would forget that `n` is
    /// positive, which is what a callee reading `h.get(0)` needs of `n ≤ h.size()`.
    fn guaranteed_bound(&self, units: &[Unit], round: &Round, hi: u32, lo: u32) -> Option<i128> {
        let bounds = self
            .sites
            .iter()
            .map(|site| site.bound(units, round, hi, lo));
        relational::loosest_guarantee(bounds, 0)
    }
}

impl SiteRef {
    /// What the site binds `canonical` to. A literal wins over a key: it is the
    /// exact value, where a key only names a term whose relations are looked up.
    fn operand(&self, canonical: u32) -> Option<SiteOperand> {
        match self.literals.get(&canonical) {
            Some(&value) => Some(SiteOperand::Literal(value)),
            None => self
                .caller_keys
                .get(&canonical)
                .map(|&key| SiteOperand::Key(key)),
        }
    }

    /// The tightest bound the caller's state puts on the callee-interface
    /// relation `hi − lo` here, or `None` when the two are unrelated. Proposal
    /// reads the bound; verification reads only whether it is `≤ 0`.
    fn bound(&self, units: &[Unit], round: &Round, hi: u32, lo: u32) -> Option<i128> {
        let solution = round.solution(self.caller)?;
        let (upper, lower) = (self.operand(hi)?, self.operand(lo)?);
        let Lifted::Facts(state) = solution.state_entering(&units[self.caller], self.node) else {
            return None;
        };
        upper.bound_over(lower, &state)
    }
}

impl SiteOperand {
    /// The tightest bound the caller's `state` puts on `self − lower`, or `None`
    /// when the two are unrelated there.
    fn bound_over(self, lower: SiteOperand, state: &Dbc) -> Option<i128> {
        let related = |hi: u32, lo: u32| {
            let c = relational::query_diff(state, hi, lo, limits::REL_MAX_HOPS);
            (c < POS_INF).then_some(c)
        };
        match (self, lower) {
            (SiteOperand::Key(h), SiteOperand::Key(l)) if h == l => None,
            (SiteOperand::Key(h), SiteOperand::Key(l)) => related(h, l),
            // `v − l` is `v + (κ0 − l)`.
            (SiteOperand::Literal(v), SiteOperand::Key(l)) => {
                related(SENTINEL_KEY, l)?.checked_add(v)
            }
            // `h − v` is `(h − κ0) − v`.
            (SiteOperand::Key(h), SiteOperand::Literal(v)) => {
                related(h, SENTINEL_KEY)?.checked_sub(v)
            }
            // Two literals relate by their values alone, no fact about the
            // caller's state, and never what an entry fact is asked for.
            (SiteOperand::Literal(_), SiteOperand::Literal(_)) => None,
        }
    }
}

impl Round {
    /// The interface relations **every** call site of each unit already proves,
    /// in that unit's own key space. Free facts: no guess, no verification round.
    pub(super) fn granted_entry_facts(&self, units: &[Unit]) -> GrantedFacts {
        units
            .iter()
            .map(|unit| {
                let sites = CallSites::of(units, unit);
                if sites.is_empty() {
                    return Vec::new();
                }
                let basis = unit.entry_basis();
                let mut granted = Vec::new();
                for hi in &basis {
                    for lo in &basis {
                        if hi.local == lo.local {
                            continue;
                        }
                        let bound = sites.guaranteed_bound(units, self, hi.canonical, lo.canonical);
                        if let Some(limit) = bound {
                            granted.push((DiffKey::new(hi.local, lo.local), MaxBound { limit }));
                        }
                    }
                }
                granted
            })
            .collect()
    }
}
