//! The formal↔actual key correspondence, and the summaries that ride it.
//!
//! A summary is stated over the **canonical interface layout** so it outlives the
//! `KeyMap` it was computed in; a call site binds those canonical keys to the
//! caller's own. This module owns both directions and nothing else — the
//! fixpoint sequences them.

use std::collections::HashMap;

use axle_common::limits;
use axle_hir_core::ids::{FunctionId, ParamId};

use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::relational::{self, Dbc, DiffKey, MaxBound, SENTINEL_KEY};

use super::unit::Unit;
use crate::hir_analyses::relational::dataflow::flow::{self, NodeFacts};
use crate::hir_analyses::relational::domain::terms::{Place, Term};
use crate::hir_analyses::relational::graph::cfg_types::CallSiteRec;
use crate::hir_analyses::relational::interproc::interface;

/// One interface term a unit tracks: its key in the shared canonical layout and
/// its key in the unit's own key space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BasisKey {
    pub(super) canonical: u32,
    pub(super) local: u32,
}

impl CallSiteRec {
    /// The caller-local key this site binds a callee's canonical interface key
    /// to, or `None` when the actual is not something the caller can name.
    ///
    /// The whole formal↔actual correspondence: κ0 is shared, a formal parameter
    /// maps to the actual's own term, a formal's size to the actual's size, and a
    /// formal's length to the actual's length when the caller tracks one. A
    /// formal with no caller key does not cross — sound, since a dropped relation
    /// proves less.
    pub(super) fn caller_key(&self, canonical: u32) -> Option<u32> {
        if canonical == SENTINEL_KEY {
            return Some(SENTINEL_KEY);
        }
        match interface::canonical_term(canonical) {
            Term::Param(i) => self.args.get(i.index())?.own,
            Term::ContainerSize(Place::Param(i)) => self.args.get(i.index())?.container_size,
            Term::Len(Place::Param(i)) => self.args.get(i.index())?.len,
            // A callee's `self.<f>` is the caller's `<receiver>.<f>`: the same
            // storage under two spellings, which is exactly what a canonical key
            // exists to bridge.
            Term::Field(f) => self.recv_fields.get(f as usize)?.own,
            Term::FieldLen(f) => self.recv_fields.get(f as usize)?.len,
            Term::Zero
            | Term::Local(_)
            | Term::Len(Place::Local(_))
            | Term::ContainerSize(Place::Local(_))
            | Term::PlaceField(..)
            | Term::PlaceFieldLen(..) => None,
        }
    }

    /// The integer literal this site passes for the formal parameter
    /// `canonical` names; `None` for any other interface key.
    pub(super) fn literal_for(&self, canonical: u32) -> Option<i128> {
        match interface::canonical_term(canonical) {
            Term::Param(i) => self.args.get(i.index())?.literal,
            Term::Zero
            | Term::Local(_)
            | Term::Len(_)
            | Term::Field(_)
            | Term::FieldLen(_)
            | Term::PlaceField(..)
            | Term::PlaceFieldLen(..)
            | Term::ContainerSize(_) => None,
        }
    }
}

impl Unit<'_> {
    /// The unit's own key for a canonical interface key — how an assumed entry
    /// precondition, stated in the shared layout, is injected into its solve.
    pub(super) fn local_key(&self, canonical: u32) -> Option<u32> {
        if canonical == SENTINEL_KEY {
            return Some(SENTINEL_KEY);
        }
        self.scan.keys.get(interface::canonical_term(canonical))
    }

    /// The interface terms the unit actually interned — the projection basis of
    /// its exit summary and of the proposals.
    pub(super) fn interface_basis(&self) -> Vec<BasisKey> {
        // The receiver's own fields. A class states its helpers' contracts over
        // them — `self.len + k <= self.cap` — and a basis of parameters alone
        // projects every one of those away before the summary is stored.
        let fields =
            (0..interface::RECEIVER_FIELDS).flat_map(|f| [Term::Field(f), Term::FieldLen(f)]);
        let params = (0..self.param_index_bound())
            .map(ParamId::new)
            .flat_map(|i| [Term::Param(i), Term::ContainerSize(Place::Param(i))]);
        let sentinel = BasisKey {
            canonical: SENTINEL_KEY,
            local: SENTINEL_KEY,
        };
        std::iter::once(sentinel)
            .chain(fields.chain(params).filter_map(|term| self.basis_key(term)))
            .collect()
    }

    /// [`Unit::interface_basis`] plus the length of every array parameter the
    /// unit tracks: the keys an **entry** fact may name.
    ///
    /// A length is an entry fact only. The buffer a formal names at entry is the
    /// actual's, so its length is the actual's; at exit the formal may name
    /// another buffer (`a = b` in the body), and a summary over it would be
    /// instantiated on the caller's actual.
    pub(super) fn entry_basis(&self) -> Vec<BasisKey> {
        let lengths = (0..self.param_index_bound())
            .map(ParamId::new)
            .filter_map(|i| self.basis_key(Term::Len(Place::Param(i))));
        let mut basis = self.interface_basis();
        basis.extend(lengths);
        basis
    }

    /// `term` in both key spaces, when the layout and the unit both hold it.
    fn basis_key(&self, term: Term) -> Option<BasisKey> {
        Some(BasisKey {
            canonical: interface::canonical_key(term)?,
            local: self.scan.keys.get(term)?,
        })
    }

    /// One past the highest parameter index, in the width terms carry.
    fn param_index_bound(&self) -> u32 {
        u32::try_from(self.param_count).unwrap_or(u32::MAX)
    }

    /// The unit's **exit summary**: what it guarantees over its interface,
    /// projected from the meet of its exit states onto the canonical layout. The
    /// kernel `summarize` eliminates every internal key, so what comes back names
    /// only terms a caller can substitute.
    pub(super) fn exit_summary(&self, out: &[NodeFacts]) -> Dbc {
        let basis = self.interface_basis();
        let exits: Vec<NodeFacts> = self.scan.exits().iter().map(|&e| out[e].clone()).collect();
        let Lifted::Facts(at_exit) = flow::meet_states(&exits) else {
            return Dbc::new();
        };
        let local: Vec<u32> = basis.iter().map(|key| key.local).collect();
        let projected = relational::summarize(&at_exit, &local, limits::REL_MAX_HOPS);
        let to_canonical: HashMap<u32, u32> =
            basis.iter().map(|key| (key.local, key.canonical)).collect();
        let mut summary = Dbc::new();
        for (edge, bound) in projected.iter() {
            let (Some(&hi), Some(&lo)) = (to_canonical.get(&edge.hi), to_canonical.get(&edge.lo))
            else {
                continue;
            };
            relational::tighten(&mut summary, DiffKey::new(hi, lo), bound.limit);
        }
        summary
    }

    /// Every callee summary instantiated at the unit's call sites, as per-node
    /// edges in the unit's own key space.
    pub(super) fn summaries_at_call_sites(
        &self,
        summaries: &HashMap<FunctionId, Dbc>,
        node_count: usize,
    ) -> Vec<Vec<(DiffKey, MaxBound)>> {
        let mut out = vec![Vec::new(); node_count];
        for site in self.scan.call_sites() {
            let Some(summary) = summaries.get(&site.callee) else {
                continue;
            };
            for (edge, bound) in summary.iter() {
                let (Some(hi), Some(lo)) = (site.caller_key(edge.hi), site.caller_key(edge.lo))
                else {
                    continue;
                };
                if hi != lo {
                    out[site.node].push((DiffKey::new(hi, lo), *bound));
                }
            }
        }
        out
    }
}
