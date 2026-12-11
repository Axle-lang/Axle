//! Stage 2 — consuming the verified class invariants to elide a container's
//! internal field-rooted bounds checks.
//!
//! Stage 1 ([`super`]) proves, per class, the difference relations
//! its fields keep across every method (`keys.length == cap`, `mask == cap - 1`,
//! …). This module turns that proof into elision fuel for a method's own
//! dataflow: the invariant is seeded at entry and re-injected after every
//! `mut self` barrier (a sibling call, inductively assumed to preserve it), the
//! proven-non-negative locals are injected as κ0 edges at every node, and a
//! masked index `slot = X & self.mask` is bounded into `[0, mask]` — but only
//! where the state actually proves `mask ≥ 0`.
//!
//! # Soundness
//! Every edge produced here is a fact the invariant / a proven-nonneg local /
//! a recognised shape genuinely establishes. The shapes (masks, quotients,
//! extrema, clamps, products) are the kernel's premise-gated transfers: each
//! adds its bound *only* when the current state proves its premise, so an
//! unbounded `while(true)` probe with no capacity guard (where `mask ≥ 0` is not
//! provable) contributes nothing and the access keeps its check. This module
//! decides which records reach them and traces each verdict. Adding only true
//! lower/upper bounds can never turn a genuinely out-of-bounds access into an
//! elided one.

use std::collections::HashSet;

use axle_common::limits;
use axle_hir_core::ids::LocalId;

use axle_sema_kernel::relational::{
    bound_clamp, bound_mask, bound_quotient, floor_extremum, scale_bound, Clamp, Dbc, DiffKey,
    MaxBound, Scaling,
};

use super::InvEdge;
use crate::hir_analyses::relational::domain::terms::{KeyMap, Term};
use crate::hir_analyses::relational::graph::cfg_types::{
    MaskRec, ProductRec, QuotientRec, SelectionRec,
};
use crate::hir_analyses::relational::trace::{self, GatedShape};

/// The class invariant as keyed difference edges over a method's keymap. Only an
/// edge whose *both* terms the method already interned is kept — an invariant
/// over a field the method never names cannot bound any of its accesses. The
/// same list serves as the entry seed and the per-barrier reinjection.
pub(crate) fn invariant_edges(keys: &mut KeyMap, inv: &[InvEdge]) -> Vec<(DiffKey, MaxBound)> {
    // Intern (not merely look up) each term: a field *read* inside a product
    // (`self.cap * loadNum`) is never interned by the CFG build, yet its `cap >= 1` /
    // `keys.length == cap` edges must seed so the masked-slot chain composes. Past the
    // key cap a term is dropped (conservative — its edge is simply not seeded).
    inv.iter()
        .filter_map(|&(hi, lo, c)| {
            Some((
                DiffKey::new(keys.intern(hi)?, keys.intern(lo)?),
                MaxBound { limit: c },
            ))
        })
        .collect()
}

/// Non-negativity edges (`0 − k ≤ 0`, i.e. `k ≥ 0`) for every proven-nonneg
/// local the method interned. A whole-function property, so it is injected at
/// *every* node (robust to the counter's own `i = i + 1`, which kills the
/// binding's stored edges): a capacity guard `probed < cap` then composes with
/// `probed ≥ 0` to prove `cap ≥ 1`, hence `mask == cap - 1 ≥ 0`.
pub(crate) fn nonneg_edges(keys: &KeyMap, nonneg: &HashSet<LocalId>) -> Vec<(DiffKey, MaxBound)> {
    // Only locals the CFG already interned matter — an un-interned nonneg local
    // names no edge in the domain, so a plain lookup (no minting) is enough.
    nonneg
        .iter()
        .filter_map(|id| {
            keys.get(Term::Local(id.0))
                .map(|k| (DiffKey::new(0, k), MaxBound { limit: 0 }))
        })
        .collect()
}

/// Bound each masked index `slot = X & M` into `[0, M]` where the state proves
/// `M >= 0` ([`bound_mask`]). An unbounded probe with no capacity guard proves
/// nothing, and the access keeps its check.
///
/// `M` is either operand of the AND, and it need not be the field itself: a mask
/// copied into a local (`let m = self.mask`) carries `m >= 0` through the copy's
/// equality edge, and that edge dies with a rebind of the field, so a stale alias
/// severs the chain rather than outliving it.
pub(crate) fn close_masks(d: &mut Dbc, masks: &[MaskRec]) {
    for m in masks {
        let gate = bound_mask(d, m.slot, m.mask, limits::REL_MAX_HOPS);
        trace::gated(GatedShape::Mask, m.slot, gate);
    }
}

/// Bound each quotient `target = (base + off) / k` into `[0, base + off]` where
/// the state proves the dividend non-negative ([`bound_quotient`]): the sift-up
/// `parent = (i - 1) / 2` under a loop guard `i >= 1` gets `parent < i`.
pub(crate) fn close_quotients(d: &mut Dbc, quotients: &[QuotientRec]) {
    for q in quotients {
        let gate = bound_quotient(d, q.target, q.base, q.offset, limits::REL_MAX_HOPS);
        trace::gated(GatedShape::Quotient, q.target, gate);
    }
}

/// Floor each recognised minimum or maximum at zero where the state proves both
/// arms non-negative ([`floor_extremum`]).
///
/// The matching upper edges are unconditional, so the CFG builder pushes them
/// straight onto the node's assume set from the same recognition
/// (`decompose::selection_operands`); this is the half that needs the solved
/// state.
pub(crate) fn close_selections(d: &mut Dbc, selections: &[SelectionRec]) {
    for s in selections {
        let gate = floor_extremum(d, s.target, s.then_arm, s.else_arm, limits::REL_MAX_HOPS);
        trace::gated(GatedShape::Extremum, s.target, gate);
    }
}

/// Add each clamp's conditional half where the state orders its two bounds
/// ([`bound_clamp`]). The half the outer call gives unconditionally is seeded by
/// the CFG builder.
pub(crate) fn close_clamps(d: &mut Dbc, clamps: &[Clamp]) {
    for &clamp in clamps {
        let gate = bound_clamp(d, clamp, limits::REL_MAX_HOPS);
        trace::gated(GatedShape::Clamp, clamp.target, gate);
    }
}

/// Apply the kernel's affine-scaling transfer to each recognised
/// `target = base * k + c` — the upward mirror of [`close_quotients`], and what
/// carries the sift-**child** index `l = 2 * i + 1` the way the quotient rule
/// carries the sift-parent.
///
/// The graph algebra and both of its premises are
/// [`scale_bound`](axle_sema_kernel::relational::scale_bound)'s; what belongs
/// here is only *which* assignments were recognised as a scaling and the trace
/// of what each one's premises came to. The ceiling premise is the reason the
/// container-size ceiling is seeded at all: an index proven `< recv.size()`
/// where the accessor returns `i32` is thereby `< 2^31`, and `2 * i + 1` on such
/// an index demonstrably fits.
pub(crate) fn close_products(d: &mut Dbc, products: &[ProductRec]) {
    for p in products {
        let scaling = Scaling {
            target: p.target,
            base: p.base,
            k: p.scale,
            c: p.offset,
            kind: p.kind,
        };
        let outcome = scale_bound(
            d,
            scaling,
            limits::REL_MAX_HOPS,
            limits::REL_PRODUCT_CEILING_HOPS,
        );
        trace::product_gate(p.target, p.base, p.scale, p.offset, outcome);
    }
}
