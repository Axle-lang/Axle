//! Call sites, seen from the callee's side.
//!
//! An interprocedural fact is discharged *at the call sites*, so this module owns
//! finding them, mapping the callee's canonical interface keys onto each
//! caller's own, and reading what a caller proves there. It also collects the
//! facts **every** site already proves — those need no candidate and no round,
//! but they must still be seeded, or a callee never learns the bound its callers
//! established.

use std::collections::HashMap;

use axle_hir::FunctionId;
use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::interval::POS_INF;
use axle_sema_kernel::relational::{query_diff, DiffKey, MaxBound};

use crate::hir_analyses::relational::interface;
use crate::hir_analyses::relational::whole_program::keys::{interface_basis, site_key};
use crate::hir_analyses::relational::whole_program::{in_state_of, Assumed, Round, Unit};
use crate::hir_analyses::relational::MAX_HOPS;

/// Every recorded call site of `callee` across the program, with the
/// canonical→local key mapping each one provides.
pub(super) struct SiteRef {
    caller: usize,
    node: usize,
    keys: HashMap<u32, u32>,
}

pub(super) fn call_sites_of(
    units: &[Unit],
    callee: FunctionId,
    callee_params: usize,
) -> Vec<SiteRef> {
    let mut out = Vec::new();
    for (caller, unit) in units.iter().enumerate() {
        for cs in unit.scan.call_sites().iter().filter(|c| c.callee == callee) {
            let keys = (0..interface::canonical_key_bound(callee_params))
                .filter_map(|c| site_key(cs, c).map(|l| (c, l)))
                .collect();
            out.push(SiteRef {
                caller,
                node: cs.node,
                keys,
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
    let (h, l) = (*site.keys.get(&hi)?, *site.keys.get(&lo)?);
    if h == l {
        return None;
    }
    let Lifted::Facts(d) = in_state_of(&units[site.caller], states, entry, site.node) else {
        return None;
    };
    let c = query_diff(&d, h, l, MAX_HOPS);
    (c < POS_INF).then_some(c)
}

pub(super) fn site_proves(units: &[Unit], round: &Round, site: &SiteRef, hi: u32, lo: u32) -> bool {
    site_bound(units, round, site, hi, lo).is_some_and(|c| c <= 0)
}

/// The `(index, bound)` pairs this function's body actually **consults** — every
/// raw `arr[i]` access, and every call site's `(argument, receiver size)` pair.
///
/// Proposal is demand-driven off this set: an invariant nothing indexes against
/// buys nothing, and the difference between "every index key against every bound
/// key" and "the pairs a real access needs" is the difference between dozens of
/// The interface relations **every** call site of each unit already proves, in
/// that unit's own key space. Free facts: no guess, no verification round.
pub(super) fn granted_entry_facts(units: &[Unit], round: &Round) -> Vec<Vec<(DiffKey, MaxBound)>> {
    units
        .iter()
        .enumerate()
        .map(|(u, unit)| {
            let sites = call_sites_of(units, unit.fid, unit.param_count);
            if sites.is_empty() {
                return Vec::new();
            }
            let basis = interface_basis(unit);
            let mut out = Vec::new();
            for &(hi, hi_local) in &basis {
                for &(lo, lo_local) in &basis {
                    if hi_local != lo_local
                        && sites.iter().all(|s| site_proves(units, round, s, hi, lo))
                    {
                        out.push((DiffKey::new(hi_local, lo_local), MaxBound(0)));
                    }
                }
            }
            let _ = u;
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
