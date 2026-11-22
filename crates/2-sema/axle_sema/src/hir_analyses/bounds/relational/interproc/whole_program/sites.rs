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
use axle_sema_kernel::relational::{
    loosest_guarantee, query_diff, Dbc, DiffKey, MaxBound, SENTINEL_KEY,
};

use super::fixpoint::{in_state_of, Assumed, Round, Unit};
use super::keys::{entry_basis, site_key};
use crate::hir_analyses::relational::domain::terms::Term;
use crate::hir_analyses::relational::interproc::interface;

/// Every recorded call site of `callee` across the program, with the
/// canonical→local key mapping each one provides.
pub(super) struct SiteRef {
    caller: usize,
    node: usize,
    keys: HashMap<u32, u32>,
    /// Canonical parameter keys the site passes an integer literal for.
    constants: HashMap<u32, i128>,
}

/// What a call site binds one canonical interface key to.
#[derive(Clone, Copy)]
enum SiteOperand {
    /// A term the caller keeps a key for: its relations live in the caller's state.
    Key(u32),
    /// An integer literal: the formal is this value at every entry through the
    /// site, and relates to a key as that key relates to κ0.
    Constant(i128),
}

impl SiteRef {
    /// What the site binds `canonical` to. A literal wins over a key: it is the
    /// exact value, where a key only names a term whose relations are looked up.
    fn operand(&self, canonical: u32) -> Option<SiteOperand> {
        match self.constants.get(&canonical) {
            Some(&value) => Some(SiteOperand::Constant(value)),
            None => self.keys.get(&canonical).map(|&key| SiteOperand::Key(key)),
        }
    }
}

/// The recorded sites of `callee`, or none when it is not [`Unit::sealed`]: a
/// list known to miss a caller must not read as "every caller proves it", and an
/// empty list is the shape every consumer already treats as "no fact".
pub(super) fn call_sites_of(units: &[Unit], callee: &Unit) -> Vec<SiteRef> {
    if !callee.sealed.is_sealed() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (caller, unit) in units.iter().enumerate() {
        for cs in unit
            .scan
            .call_sites()
            .iter()
            .filter(|c| c.callee == callee.fid)
        {
            let canonical = 0..interface::canonical_key_bound(callee.param_count);
            let keys = canonical
                .clone()
                .filter_map(|c| site_key(cs, c).map(|l| (c, l)))
                .collect();
            let constants = canonical
                .filter_map(|c| match interface::canonical_term(c) {
                    Term::Param(i) => cs.args.get(i as usize)?.constant.map(|v| (c, v)),
                    _ => None,
                })
                .collect();
            out.push(SiteRef {
                caller,
                node: cs.node,
                keys,
                constants,
            });
        }
    }
    out
}

/// The tightest bound the caller's state puts on the callee-interface relation
/// `hi − lo` at `site`, or `None` when the two are unrelated there. Proposal
/// reads the bound; verification reads only whether it is `≤ 0`.
pub(super) fn site_bound(
    units: &[Unit],
    round: &Round,
    site: &SiteRef,
    hi: u32,
    lo: u32,
) -> Option<i128> {
    let (entry, states) = round.states[site.caller].as_ref()?;
    let (h, l) = (site.operand(hi)?, site.operand(lo)?);
    let Lifted::Facts(d) = in_state_of(&units[site.caller], states, entry, site.node) else {
        return None;
    };
    match (h, l) {
        (SiteOperand::Key(h), SiteOperand::Key(l)) if h == l => None,
        (SiteOperand::Key(h), SiteOperand::Key(l)) => finite_bound(&d, h, l),
        // `v − l` is `v + (κ0 − l)`.
        (SiteOperand::Constant(v), SiteOperand::Key(l)) => {
            finite_bound(&d, SENTINEL_KEY, l)?.checked_add(v)
        }
        // `h − v` is `(h − κ0) − v`.
        (SiteOperand::Key(h), SiteOperand::Constant(v)) => {
            finite_bound(&d, h, SENTINEL_KEY)?.checked_sub(v)
        }
        // Two literals relate by their values alone, no fact about the caller's
        // state, and never what an entry fact is asked for.
        (SiteOperand::Constant(_), SiteOperand::Constant(_)) => None,
    }
}

/// The tightest finite bound `d` puts on `hi − lo`, or `None` when the two are
/// unrelated.
fn finite_bound(d: &Dbc, hi: u32, lo: u32) -> Option<i128> {
    let c = query_diff(d, hi, lo, limits::REL_MAX_HOPS);
    (c < POS_INF).then_some(c)
}

pub(super) fn site_proves(units: &[Unit], round: &Round, site: &SiteRef, hi: u32, lo: u32) -> bool {
    site_bound(units, round, site, hi, lo).is_some_and(|c| c <= 0)
}

/// The bound `hi − lo ≤ c` that **every** site guarantees, with the loosest `c`
/// any site leaves — or `None` when some site relates the pair only above zero
/// or not at all.
///
/// The exact `c`, not a flattened `0`: a caller under `while (n > 0)` proves
/// `0 − n ≤ −1`, and an entry fact stored as `≤ 0` would forget that `n` is
/// positive, which is what a callee reading `h.get(0)` needs of `n ≤ h.size()`.
fn guaranteed_bound(
    units: &[Unit],
    round: &Round,
    sites: &[SiteRef],
    hi: u32,
    lo: u32,
) -> Option<i128> {
    loosest_guarantee(
        sites
            .iter()
            .map(|site| site_bound(units, round, site, hi, lo)),
        0,
    )
}

/// The interface relations **every** call site of each unit already proves, in
/// that unit's own key space. Free facts: no guess, no verification round.
pub(super) fn granted_entry_facts(units: &[Unit], round: &Round) -> Vec<Vec<(DiffKey, MaxBound)>> {
    units
        .iter()
        .map(|unit| {
            let sites = call_sites_of(units, unit);
            if sites.is_empty() {
                return Vec::new();
            }
            let basis = entry_basis(unit);
            let mut out = Vec::new();
            for &(hi, hi_local) in &basis {
                for &(lo, lo_local) in &basis {
                    if hi_local == lo_local {
                        continue;
                    }
                    if let Some(bound) = guaranteed_bound(units, round, &sites, hi, lo) {
                        out.push((DiffKey::new(hi_local, lo_local), MaxBound { limit: bound }));
                    }
                }
            }
            out
        })
        .collect()
}

/// Fold the granted facts into each unit's entry seed.
pub(super) fn add_granted(assumed: &mut [Assumed], granted: &[Vec<(DiffKey, MaxBound)>]) {
    for (a, g) in assumed.iter_mut().zip(granted) {
        a.entry.extend(g.iter().copied());
    }
}
