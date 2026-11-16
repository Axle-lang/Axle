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
//! two's-complement AND genuinely establishes. [`close_masks`] is the one
//! conditional step: it adds the AND bound *only* when the current state proves
//! the mask field non-negative, so an unbounded `while(true)` probe with no
//! capacity guard (where `mask ≥ 0` is not provable) contributes nothing and the
//! access keeps its check. Adding only true lower/upper bounds can never turn a
//! genuinely out-of-bounds access into an elided one.

use std::collections::HashSet;

use axle_common::limits;
use axle_hir::LocalId;

use axle_sema_kernel::relational::{query_diff, scale_bound, tighten, Dbc, DiffKey, MaxBound};

use super::InvEdge;
use crate::hir_analyses::relational::domain::decompose::Selection;
use crate::hir_analyses::relational::domain::terms::{KeyMap, Term};
use crate::hir_analyses::relational::graph::cfg_types::{
    ClampRec, MaskRec, ProductRec, QuotientRec, SelectionRec,
};
use crate::hir_analyses::relational::trace;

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

/// Materialise the bound a masked index proves — `slot = X & M` gives
/// `0 ≤ slot ≤ M` — but **only** when the current state proves `M ≥ 0`
/// (`0 − M ≤ 0`). If it cannot (an unbounded probe with no capacity guard),
/// nothing is added and the access keeps its check. The difference-domain
/// analogue of the `range` pass's `m >= 0` literal-mask guard.
///
/// `M` is either operand of the AND, and it need not be the field itself: a mask
/// copied into a local (`let m = self.mask`) carries `m >= 0` through the copy's
/// equality edge, and that edge dies with a rebind of the field, so a stale alias
/// severs the chain rather than outliving it. This is the one conditional step in
/// the module — it adds nothing unless the premise holds.
pub(crate) fn close_masks(d: &mut Dbc, masks: &[MaskRec]) {
    for m in masks {
        if query_diff(d, 0, m.mask, limits::REL_MAX_HOPS) <= 0 {
            tighten(d, DiffKey::new(m.slot, m.mask), 0); // slot − mask ≤ 0
            tighten(d, DiffKey::new(0, m.slot), 0); // 0 − slot ≤ 0  (slot ≥ 0)
        }
    }
}

/// Materialise the bound a quotient proves — `target = (base + off) / k` (`k ≥ 1`)
/// gives `0 ≤ target ≤ base + off` — but **only** when the current state proves
/// the dividend non-negative (`base + off ≥ 0`, i.e. `0 − base ≤ off`). Integer
/// division truncates toward zero, so for a negative dividend `q / k ≥ q` and the
/// `target ≤ base + off` upper bound is false; withholding it there keeps the
/// access checked. Mirrors [`close_masks`] — the sift-up `parent = (i − 1) / 2`
/// under a loop guard `i ≥ 1` gets `parent ≤ i − 1 < i` and `parent ≥ 0`.
pub(crate) fn close_quotients(d: &mut Dbc, quotients: &[QuotientRec]) {
    for q in quotients {
        // dividend `base + offset ≥ 0`  ⟺  `0 − base ≤ offset`.
        if query_diff(d, 0, q.base, limits::REL_MAX_HOPS) <= q.offset {
            tighten(d, DiffKey::new(q.target, q.base), q.offset); // target − base ≤ offset
            tighten(d, DiffKey::new(0, q.target), 0); // 0 − target ≤ 0  (target ≥ 0)
        }
    }
}

/// Materialise the floor a minimum proves — `target = a < b ? a : b` is `>= 0`
/// when **both** operands are — but only where the current state proves both.
/// One non-negative operand is not enough: the minimum is the *other* one
/// whenever that one is smaller, so a single floor would be a claim about a
/// value the selection may never take. Mirrors [`close_masks`] and
/// [`close_quotients`] — it adds nothing unless the premise holds.
///
/// The matching upper edges are unconditional, so the CFG builder pushes them
/// straight onto the node's assume set from the same recognition
/// (`decompose::selection_operands`); this is the half that needs the solved
/// state, which is why the rule is split across the two modules.
pub(crate) fn close_selections(d: &mut Dbc, selections: &[SelectionRec]) {
    for s in selections {
        if query_diff(d, 0, s.then_arm, limits::REL_MAX_HOPS) <= 0
            && query_diff(d, 0, s.else_arm, limits::REL_MAX_HOPS) <= 0
        {
            tighten(d, DiffKey::new(0, s.target), 0); // 0 − target ≤ 0  (target ≥ 0)
        }
    }
}

/// Materialise the bound a clamp proves — `max(min(v, X), B)` is `X` when
/// `B <= X` and `B` otherwise, so `target <= X` holds only where the state
/// orders them; `min(max(v, X), B)` mirrors it with `target >= X` once
/// `X <= B`. Each half is the one the outer call does *not* already give
/// unconditionally, which the CFG builder seeds straight onto the node.
///
/// The ordering is read off the solved state, so a clamp whose bounds the state
/// cannot compare adds nothing and the access keeps its check. An offset
/// difference that overflows leaves the premise unproven.
pub(crate) fn close_clamps(d: &mut Dbc, clamps: &[ClampRec]) {
    for c in clamps {
        match c.outer {
            Selection::Max => {
                // `B <= X`  ⟺  `bound − operand <= operand_offset − bound_offset`.
                let Some(gap) = c.operand_offset.checked_sub(c.bound_offset) else {
                    continue;
                };
                if query_diff(d, c.bound, c.operand, limits::REL_MAX_HOPS) <= gap {
                    tighten(d, DiffKey::new(c.target, c.operand), c.operand_offset);
                }
            }
            Selection::Min => {
                // `X <= B`  ⟺  `operand − bound <= bound_offset − operand_offset`.
                let (Some(gap), Some(floor)) = (
                    c.bound_offset.checked_sub(c.operand_offset),
                    c.operand_offset.checked_neg(),
                ) else {
                    continue;
                };
                if query_diff(d, c.operand, c.bound, limits::REL_MAX_HOPS) <= gap {
                    tighten(d, DiffKey::new(c.operand, c.target), floor);
                }
            }
        }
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
        let outcome = scale_bound(
            d,
            p.target,
            p.base,
            p.scale,
            p.offset,
            limits::REL_MAX_HOPS,
            limits::REL_PRODUCT_CEILING_HOPS,
        );
        trace::product_gate(p.target, p.base, p.scale, p.offset, outcome);
    }
}
