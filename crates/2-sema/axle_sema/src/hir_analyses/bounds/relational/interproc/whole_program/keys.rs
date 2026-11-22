//! The formal↔actual key correspondence, and the summaries that ride it.
//!
//! A summary is stated over the **canonical interface layout** so it outlives the
//! `KeyMap` it was computed in; a call site binds those canonical keys to the
//! caller's own. This module owns both directions and nothing else — the
//! fixpoint sequences them.

use std::collections::HashMap;

use axle_common::limits;
use axle_hir::FunctionId;

use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::relational::{summarize, tighten, Dbc, DiffKey, MaxBound};

use super::fixpoint::Unit;
use crate::hir_analyses::relational::dataflow::flow::{meet_states, NodeFacts};
use crate::hir_analyses::relational::domain::terms;
use crate::hir_analyses::relational::graph::cfg_types::CallSiteRec;
use crate::hir_analyses::relational::interproc::interface;

/// The caller-local key a call site binds a callee's canonical interface key to,
/// or `None` when the actual is not something the caller can name.
///
/// The whole formal↔actual correspondence: κ0 is shared, a formal parameter maps
/// to the actual's own term, a formal's size to the actual's size, and a
/// formal's length to the actual's length when the caller tracks one. A formal
/// with no caller key does not cross — sound, since a dropped relation proves
/// less.
pub(super) fn site_key(cs: &CallSiteRec, canonical: u32) -> Option<u32> {
    if canonical == 0 {
        return Some(0);
    }
    match interface::canonical_term(canonical) {
        terms::Term::Param(i) => cs.args.get(i as usize)?.own,
        terms::Term::ContainerSize(terms::Place::Param(i)) => {
            cs.args.get(i as usize)?.container_size
        }
        terms::Term::Len(terms::Place::Param(i)) => cs.args.get(i as usize)?.len,
        // A callee's `self.<f>` is the caller's `<receiver>.<f>`: the same
        // storage under two spellings, which is exactly what a canonical key
        // exists to bridge. `None` when the caller holds no key for it — the
        // relation then does not cross, which proves less and never more.
        terms::Term::Field(f) => cs.recv_fields.get(f as usize)?.own,
        terms::Term::FieldLen(f) => cs.recv_fields.get(f as usize)?.len,
        _ => None,
    }
}

/// A unit's own local key for a canonical interface key — how an assumed entry
/// precondition, stated in the shared layout, is injected into that function's
/// solve.
pub(super) fn local_key(unit: &Unit, canonical: u32) -> Option<u32> {
    if canonical == 0 {
        return Some(0);
    }
    unit.scan.keys.get(interface::canonical_term(canonical))
}

/// The canonical interface keys a unit actually interned, paired with their local
/// keys — the projection basis for its exit summary.
pub(super) fn interface_basis(unit: &Unit) -> Vec<(u32, u32)> {
    let mut out = vec![(0u32, 0u32)];
    // The receiver's own fields. A class states its helpers' contracts over
    // them — `self.len + k <= self.cap` — and a basis of parameters alone
    // projects every one of those away before the summary is stored.
    for f in 0..interface::RECEIVER_FIELDS {
        for term in [terms::Term::Field(f), terms::Term::FieldLen(f)] {
            if let (Some(c), Some(l)) = (interface::canonical_key(term), unit.scan.keys.get(term)) {
                out.push((c, l));
            }
        }
    }
    for i in 0..unit.param_count as u32 {
        for term in [
            terms::Term::Param(i),
            terms::Term::ContainerSize(terms::Place::Param(i)),
        ] {
            if let (Some(c), Some(l)) = (interface::canonical_key(term), unit.scan.keys.get(term)) {
                out.push((c, l));
            }
        }
    }
    out
}

/// [`interface_basis`] plus the length of every array parameter the unit
/// tracks: the keys an **entry** fact may name.
///
/// A length is an entry fact only. The buffer a formal names at entry is the
/// actual's, so its length is the actual's; at exit the formal may name another
/// buffer (`a = b` in the body), and a summary over it would be instantiated on
/// the caller's actual. The exit summary and the proposals keep
/// [`interface_basis`].
pub(super) fn entry_basis(unit: &Unit) -> Vec<(u32, u32)> {
    let mut out = interface_basis(unit);
    for i in 0..unit.param_count as u32 {
        let term = terms::Term::Len(terms::Place::Param(i));
        if let (Some(c), Some(l)) = (interface::canonical_key(term), unit.scan.keys.get(term)) {
            out.push((c, l));
        }
    }
    out
}

/// A unit's **exit summary**: what it guarantees over its interface, projected
/// from the meet of its exit states onto the canonical layout. The kernel
/// `summarize` eliminates every internal key, so what comes back names only
/// terms a caller can substitute.
pub(super) fn exit_summary(unit: &Unit, out: &[NodeFacts]) -> Dbc {
    let basis = interface_basis(unit);
    let exits: Vec<NodeFacts> = unit.scan.exits().iter().map(|&e| out[e].clone()).collect();
    let Lifted::Facts(at_exit) = meet_states(&exits) else {
        return Dbc::new();
    };
    let local: Vec<u32> = basis.iter().map(|&(_, l)| l).collect();
    let projected = summarize(&at_exit, &local, limits::REL_MAX_HOPS);
    let to_canonical: HashMap<u32, u32> = basis.iter().map(|&(c, l)| (l, c)).collect();
    let mut summary = Dbc::new();
    for (edge, bound) in projected.iter() {
        let (Some(&hi), Some(&lo)) = (to_canonical.get(&edge.hi), to_canonical.get(&edge.lo))
        else {
            continue;
        };
        tighten(&mut summary, DiffKey::new(hi, lo), bound.limit);
    }
    summary
}

/// Instantiate every callee summary at `unit`'s call sites, as per-node edges in
/// the caller's own key space.
pub(super) fn instantiate(
    unit: &Unit,
    summaries: &HashMap<FunctionId, Dbc>,
    node_count: usize,
) -> Vec<Vec<(DiffKey, MaxBound)>> {
    let mut out = vec![Vec::new(); node_count];
    for cs in unit.scan.call_sites() {
        let Some(summary) = summaries.get(&cs.callee) else {
            continue;
        };
        for (edge, bound) in summary.iter() {
            let (Some(hi), Some(lo)) = (site_key(cs, edge.hi), site_key(cs, edge.lo)) else {
                continue;
            };
            if hi != lo {
                out[cs.node].push((DiffKey::new(hi, lo), *bound));
            }
        }
    }
    out
}
