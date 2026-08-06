//! The Axle-side term model for the relational bounds pass — the vocabulary
//! that maps HIR expressions onto the kernel's opaque `u32` keys.
//!
//! The kernel ([`axle_sema_kernel::relational`]) never names an Axle type: it
//! sees only `DiffKey { hi, lo }` over `u32`. This module owns the whole
//! mapping — [`Term`] → key via [`KeyMap`]. The *policy* of which comparison
//! shape means which constraint — turning an HIR condition into seed edges —
//! lives one layer up in [`crate::hir_analyses::relational::decompose`]; this file only defines the terms
//! those edges are stated over and the interning table that keys them.

use std::collections::HashMap;

/// A tracked term — the subject of a difference relation. Kept deliberately
/// small: the relational upper-bound proof needs bare bindings, the array a
/// length belongs to, and the constant zero (for the `≥ 0` composition). An
/// index with an arithmetic offset is not a term here (it is not tracked),
/// which keeps every seeded relation a plain `x − y ≤ c`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Term {
    /// The constant `0` (κ0) — lets `i ≥ 0` ride the same constraint graph.
    Zero,
    Local(u32),
    Param(u32),
    /// `place.length` — the element count of the array bound to `place`. The
    /// length term of a receiver, related to an index by a `< length` guard.
    Len(Place),
    /// `self.<field_index>` — a self-rooted scalar field (a `cap` / `len` /
    /// `mask`), the subject of a class invariant. Self-rooted only: a field on
    /// any other receiver would not be coarse-stable.
    Field(u32),
    /// `(self.<field_index>).length` — the element count of a self-rooted
    /// buffer field, related to a scalar field by the verified class invariant
    /// (`keys.length == cap`).
    FieldLen(u32),
    /// `place.<field_index>` — a scalar field of an arbitrary bare place (a
    /// param / local), not only `self`. The place-rooted generalisation of
    /// [`Term::Field`]: it lets a class invariant instantiated onto a parameter
    /// (`arr.count <= arr.data.length`) bound a `arr.data[i]` access — "elide any
    /// field from any field", not only self-rooted. Coarse-stable like
    /// [`Term::ContainerSize`]: a rebind of the place, or a mutating call,
    /// invalidates it.
    PlaceField(Place, u32),
    /// `(place.<field_index>).length` — the element count of a buffer field of
    /// an arbitrary bare place. The place-rooted generalisation of
    /// [`Term::FieldLen`] (the length side of the same invariant).
    PlaceFieldLen(Place, u32),
    /// `place.size()` — the **logical** size a recognised length accessor
    /// returns for the container bound to `place` (a `Local`/`Param`), distinct
    /// from `Len(place)` (the physical buffer length). Rooted on a bare place,
    /// the same coarse-stability class as [`Term::Len`]: a rebind of the place
    /// kills it, and a mutating call is invalidated by the size-effect transfer
    /// (a non-shrinking call keeps its `X ≤ size` lower edges; a shrinking /
    /// unknown call drops them). The bridge an interprocedural `i < size ≤
    /// recv.size()` fact rides.
    ContainerSize(Place),
}

/// The binding an array length belongs to — a bare local or parameter. A
/// field or call receiver is not modelled here (its length key would not be
/// stable across a mutation the coarse invalidation cannot see).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Place {
    Local(u32),
    Param(u32),
}

/// A difference constraint `hi − lo ≤ c` over [`Term`]s, before key assignment.
#[derive(Clone, Copy, Debug)]
pub(super) struct Rel {
    pub(super) hi: Term,
    pub(super) lo: Term,
    pub(super) c: i128,
}

/// Assigns a stable `u32` key to each tracked [`Term`], capped at
/// [`axle_common::limits::REL_MAX_KEYS`]. Key `0` is always [`Term::Zero`]
/// (κ0), so the kernel can compose non-negativity. A term minted past the cap
/// is refused (`None`), which is conservative — its relations are never seeded,
/// so its accesses keep their bounds check.
pub(super) struct KeyMap {
    to_key: HashMap<Term, u32>,
}

impl KeyMap {
    pub(super) fn new() -> Self {
        let mut to_key = HashMap::new();
        to_key.insert(Term::Zero, 0);
        KeyMap { to_key }
    }

    /// The key for `t`, minting a fresh one on first sight. `None` once the cap
    /// is reached (conservative — the term becomes untrackable).
    pub(super) fn intern(&mut self, t: Term) -> Option<u32> {
        if let Some(&k) = self.to_key.get(&t) {
            return Some(k);
        }
        if self.to_key.len() >= axle_common::limits::REL_MAX_KEYS {
            return None;
        }
        let k = self.to_key.len() as u32;
        self.to_key.insert(t, k);
        Some(k)
    }

    /// The key for `t` if it was already interned, without minting.
    pub(super) fn get(&self, t: Term) -> Option<u32> {
        self.to_key.get(&t).copied()
    }

    /// Every interned key. The grow transfer enumerates these to test `t <= cap`.
    pub(super) fn all_keys(&self) -> Vec<u32> {
        self.to_key.values().copied().collect()
    }

    /// The keys of every bare-binding term (`Local` / `Param`) — the index /
    /// counter side of a `size ≤ recv.size()` relation.
    pub(super) fn binding_keys(&self) -> Vec<u32> {
        self.to_key
            .iter()
            .filter(|(t, _)| matches!(t, Term::Local(_) | Term::Param(_)))
            .map(|(_, &k)| k)
            .collect()
    }

    /// The keys of every interned field term — self-rooted (`Field`/`FieldLen`)
    /// **and** place-rooted (`PlaceField`/`PlaceFieldLen`) — the set a call /
    /// closure / concurrency barrier invalidates wholesale (any of them may be
    /// mutated through the receiver). Also the field subgraph `close_over`
    /// materialises, so an invariant chain survives a sparse merge.
    pub(super) fn field_keys(&self) -> Vec<u32> {
        self.to_key
            .iter()
            .filter(|(t, _)| {
                matches!(
                    t,
                    Term::Field(_)
                        | Term::FieldLen(_)
                        | Term::PlaceField(_, _)
                        | Term::PlaceFieldLen(_, _)
                )
            })
            .map(|(_, &k)| k)
            .collect()
    }

    /// The keys of every place-rooted field term (`PlaceField`/`PlaceFieldLen`)
    /// naming `place` — invalidated when `place` is rebound.
    pub(super) fn place_field_keys(&self, place: Place) -> Vec<u32> {
        self.to_key
            .iter()
            .filter(|(t, _)| {
                matches!(t, Term::PlaceField(p, _) | Term::PlaceFieldLen(p, _) if *p == place)
            })
            .map(|(_, &k)| k)
            .collect()
    }

    /// The keys of every interned `ContainerSize` term — the set a call
    /// invalidates wholesale (a container may be mutated through an alias), the
    /// call then re-asserting only the refined per-arg effects.
    pub(super) fn container_size_keys(&self) -> Vec<u32> {
        self.to_key
            .iter()
            .filter(|(t, _)| matches!(t, Term::ContainerSize(_)))
            .map(|(_, &k)| k)
            .collect()
    }

    /// The keys of every interned **upper-bound** term — a physical buffer
    /// length (`Len` / `FieldLen` / `PlaceFieldLen`) or a logical container size
    /// (`ContainerSize`). These are the right-hand sides an index is proven
    /// `< bound` against; the loop-header merge pins each `binding − bound`
    /// relation over *this* set so a transitive `idx < len` (or `idx < size`)
    /// survives the sparse join, regardless of which flavour of length it is.
    pub(super) fn bound_keys(&self) -> Vec<u32> {
        self.to_key
            .iter()
            .filter(|(t, _)| {
                matches!(
                    t,
                    Term::Len(_)
                        | Term::FieldLen(_)
                        | Term::PlaceFieldLen(_, _)
                        | Term::ContainerSize(_)
                )
            })
            .map(|(_, &k)| k)
            .collect()
    }

    /// The interned field terms (`Field` / `FieldLen`) plus the zero key — the
    /// terms a class invariant is stated over. Deterministically ordered (by
    /// key) so inference is reproducible.
    pub(super) fn field_terms(&self) -> Vec<Term> {
        let mut ts: Vec<(u32, Term)> = self
            .to_key
            .iter()
            .filter(|(t, _)| matches!(t, Term::Field(_) | Term::FieldLen(_) | Term::Zero))
            .map(|(&t, &k)| (k, t))
            .collect();
        ts.sort_unstable_by_key(|&(k, _)| k);
        ts.into_iter().map(|(_, t)| t).collect()
    }

    /// The interned keys a write to `binding` invalidates: the binding's own
    /// term and the `Len` term of the array it may name (a rebind changes the
    /// array's length too). A term never interned contributes no key.
    pub(super) fn kill_keys(&self, binding: Term) -> Vec<u32> {
        // A rebind of a place kills both its physical `Len` and its logical
        // `ContainerSize` term (both name the place that no longer holds).
        let related: Vec<Term> = match binding {
            Term::Local(id) => vec![
                Term::Len(Place::Local(id)),
                Term::ContainerSize(Place::Local(id)),
            ],
            Term::Param(id) => vec![
                Term::Len(Place::Param(id)),
                Term::ContainerSize(Place::Param(id)),
            ],
            // Rebinding a buffer field changes its length too.
            Term::Field(idx) => vec![Term::FieldLen(idx)],
            Term::Zero
            | Term::Len(_)
            | Term::FieldLen(_)
            | Term::ContainerSize(_)
            | Term::PlaceField(_, _)
            | Term::PlaceFieldLen(_, _) => Vec::new(),
        };
        // A rebind of a bare place also invalidates every field-rooted term of
        // that place (`arr = other` drops `arr.count`, `arr.data.length`, …).
        let place = match binding {
            Term::Local(id) => Some(Place::Local(id)),
            Term::Param(id) => Some(Place::Param(id)),
            _ => None,
        };
        std::iter::once(binding)
            .chain(related)
            .filter_map(|t| self.get(t))
            .chain(place.into_iter().flat_map(|p| self.place_field_keys(p)))
            .collect()
    }
}
