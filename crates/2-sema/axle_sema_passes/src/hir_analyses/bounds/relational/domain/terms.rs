//! The Axle-side term model for the relational bounds pass — the vocabulary
//! that maps HIR expressions onto the kernel's opaque `u32` keys.
//!
//! The kernel ([`axle_sema_kernel::relational`]) never names an Axle type: it
//! sees only `DiffKey { hi, lo }` over `u32`. This module owns the whole
//! mapping — [`Term`] → key via [`KeyMap`]. The *policy* of which comparison
//! shape means which constraint — turning an HIR condition into seed edges —
//! lives one layer up in [`super::decompose`]; this file only defines the terms
//! those edges are stated over and the interning table that keys them.

use std::collections::HashSet;
use std::iter;

use axle_common::limits;
use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::verdict::FieldSlot;

use axle_hir::expr::{Binding, HirExpr};
use axle_hir::query::BindingWrites;
use axle_hir::stmt::HirBlock;

use axle_sema_kernel::relational::KeyIntern;

use super::field_classes::{FieldClasses, Rooting};

/// A tracked term — the subject of a difference relation. Kept deliberately
/// small: the relational upper-bound proof needs bare bindings, the array a
/// length belongs to, and the constant zero (for the `≥ 0` composition). An
/// index with an arithmetic offset is not a term here (it is not tracked),
/// which keeps every seeded relation a plain `x − y ≤ c`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Term {
    /// The constant `0` (κ0) — lets `i ≥ 0` ride the same constraint graph.
    Zero,
    Local(LocalId),
    Param(ParamId),
    /// `place.length` — the element count of the array bound to `place`. The
    /// length term of a receiver, related to an index by a `< length` guard.
    Len(Place),
    /// `self.<field_index>` — a self-rooted scalar field (a `cap` / `len` /
    /// `mask`), the subject of a class invariant. Self-rooted only: a field on
    /// any other receiver would not be coarse-stable.
    Field(FieldIndex),
    /// `(self.<field_index>).length` — the element count of a self-rooted
    /// buffer field, related to a scalar field by the verified class invariant
    /// (`keys.length == cap`).
    FieldLen(FieldIndex),
    /// `place.<field_index>` — a scalar field of an arbitrary bare place (a
    /// param / local), not only `self`. The place-rooted generalisation of
    /// [`Term::Field`]: it lets a class invariant instantiated onto a parameter
    /// (`arr.count <= arr.data.length`) bound a `arr.data[i]` access — "elide any
    /// field from any field", not only self-rooted. Coarse-stable like
    /// [`Term::ContainerSize`]: a rebind of the place, or a mutating call,
    /// invalidates it.
    PlaceField(Place, FieldIndex),
    /// `(place.<field_index>).length` — the element count of a buffer field of
    /// an arbitrary bare place. The place-rooted generalisation of
    /// [`Term::FieldLen`] (the length side of the same invariant).
    PlaceFieldLen(Place, FieldIndex),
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

impl From<Binding> for Term {
    fn from(binding: Binding) -> Term {
        match binding {
            Binding::Local(id) => Term::Local(id),
            Binding::Param(id) => Term::Param(id),
        }
    }
}

impl From<Binding> for Place {
    fn from(binding: Binding) -> Place {
        match binding {
            Binding::Local(id) => Place::Local(id),
            Binding::Param(id) => Place::Param(id),
        }
    }
}

impl Place {
    /// The binding `expr` is, when it is a bare `Local` / `Param` read and
    /// nothing else: a field, an array length or any compound operand is not a
    /// place an array length or a container size belongs to.
    pub(crate) fn named_by(expr: &HirExpr) -> Option<Place> {
        Binding::named_by(expr).map(Place::from)
    }
}

impl Term {
    /// A bare `Local` / `Param` read as a term, and `None` for anything else —
    /// the one mapping the container guards' `q > self.field` recognisers read
    /// their `q` through.
    pub(crate) fn named_by(expr: &HirExpr) -> Option<Term> {
        Binding::named_by(expr).map(Term::from)
    }

    /// A term of a class invariant, told of `self`, told of the object at `place`:
    /// `self.count` is read as `place.count`. A term `self` does not root says the same
    /// of both.
    pub(crate) fn rooted_at(self, place: Place) -> Term {
        match self {
            Term::Field(field) => Term::PlaceField(place, field),
            Term::FieldLen(field) => Term::PlaceFieldLen(place, field),
            Term::Zero
            | Term::Local(_)
            | Term::Param(_)
            | Term::Len(_)
            | Term::PlaceField(..)
            | Term::PlaceFieldLen(..)
            | Term::ContainerSize(_) => self,
        }
    }

    /// The bare-binding terms (`Local` / `Param`) that appear as a mutation target
    /// (`=`, `op=`, `++` / `--`) **or whose address is taken** (`&q`) anywhere in
    /// `body`. A guard `q > self.f` is only trustworthy at a *later* call `M(q)`
    /// when `q` is **not** in this set: a store may change it between the guard and the
    /// call, and so may a `*p = …` once `&q` escapes to a pointer `p`.
    pub(crate) fn reassigned_in(body: &HirBlock) -> HashSet<Term> {
        let writes = body.binding_writes();
        let locals = writes.locals.iter().map(|id| Term::Local(*id));
        let params = writes.params.iter().map(|id| Term::Param(*id));
        locals.chain(params).collect()
    }

    /// Whether the term keeps the value it held at loop entry across a body
    /// that writes `writes`: the constant zero always, a bare binding no write
    /// touches. A field or a length is refused even with no visible write,
    /// because the range evaluates it once and a call may change it in between.
    pub(crate) fn frozen_across(&self, writes: &BindingWrites) -> bool {
        match self {
            Term::Zero => true,
            Term::Local(id) => !writes.locals.contains(id),
            Term::Param(id) => !writes.params.contains(id),
            _ => false,
        }
    }
}

/// The binding an array length belongs to — a bare local or parameter. A
/// field or call receiver is not modelled here (its length key would not be
/// stable across a mutation the coarse invalidation cannot see).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Place {
    Local(LocalId),
    Param(ParamId),
}

/// What a store overwrites, in the terms the kill rule reads.
///
/// A field store is told apart by the field it fills, never by the name it is
/// spelled through: the receiver may be the guarded place, a local alias of
/// it, a field path that reaches the same object, or another instance whose
/// invariant is assumed. Killing only the spelled place leaves a relation over
/// the same object standing under another name, which is a stale size or an
/// out-of-bounds read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Overwrite {
    /// A binding written by name: `x = …`, a loop variable, an escaping `&x`.
    Binding(Term),
    /// This field of whatever object the receiver denotes: every term over
    /// the field's index rooted at an object of a class the store can reach,
    /// and every such object's container size, since a size accessor returns a
    /// field.
    Field(FieldSlot),
    /// A store through a pointer, which may land in any field of any object.
    AnyField,
}

/// A difference constraint `hi − lo ≤ c` over [`Term`]s, before key assignment.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rel {
    pub(crate) hi: Term,
    pub(crate) lo: Term,
    pub(crate) c: i128,
}

/// The Axle-side vocabulary over the kernel's term table: [`Term`] → `u32`
/// key, plus the by-shape queries the transfers ask of it ("which keys are
/// fields", "which are bounds", "what does a write to this binding kill").
///
/// The table itself is [`KeyIntern`] — the kernel owns the three properties
/// every analysis riding the difference-bound domain needs from a key
/// assignment: [`Term::Zero`] reserved at key 0 so non-negativity composes as
/// `κ0 − i ≤ 0`, a hard cap at [`axle_common::limits::REL_MAX_KEYS`] refused
/// conservatively (an unkeyable term is simply never related, so its accesses
/// keep their bounds check), and iteration in mint order.
///
/// That last property is why the queries below go through `keys_where` rather
/// than filtering a hash map: they feed transfers whose hop budget makes the
/// enumeration order observable, so a key list in hash order would let the
/// analysis's own output vary between runs over identical input. Ordering is
/// structural here rather than something each query has to remember.
pub(crate) struct KeyMap {
    keys: KeyIntern<Term>,
}

impl KeyMap {
    pub(crate) fn new() -> Self {
        KeyMap {
            keys: KeyIntern::new(Term::Zero, limits::REL_MAX_KEYS),
        }
    }

    /// The key for `t`, minting a fresh one on first sight. `None` once the cap
    /// is reached (conservative — the term becomes untrackable).
    pub(crate) fn intern(&mut self, t: Term) -> Option<u32> {
        self.keys.intern(t)
    }

    /// The key for `t` if it was already interned, without minting.
    pub(crate) fn get(&self, t: Term) -> Option<u32> {
        self.keys.get(&t)
    }

    /// Every interned key. The grow transfer enumerates these to test `t <= cap`.
    pub(crate) fn all_keys(&self) -> Vec<u32> {
        self.keys.keys().collect()
    }

    /// The interning table itself, for a kernel engine that reads every term.
    pub(crate) fn table(&self) -> &KeyIntern<Term> {
        &self.keys
    }

    /// The keys of every bare-binding term (`Local` / `Param`) — the index /
    /// counter side of a `size ≤ recv.size()` relation.
    pub(crate) fn binding_keys(&self) -> Vec<u32> {
        self.keys
            .keys_where(|t| matches!(t, Term::Local(_) | Term::Param(_)))
    }

    /// The keys of every interned field term — self-rooted (`Field`/`FieldLen`)
    /// **and** place-rooted (`PlaceField`/`PlaceFieldLen`) — the set a call /
    /// closure / concurrency barrier invalidates wholesale (any of them may be
    /// mutated through the receiver). Also the field subgraph `close_over`
    /// materialises, so an invariant chain survives a sparse merge.
    pub(crate) fn field_keys(&self) -> Vec<u32> {
        self.keys.keys_where(|t| {
            matches!(
                t,
                Term::Field(_)
                    | Term::FieldLen(_)
                    | Term::PlaceField(_, _)
                    | Term::PlaceFieldLen(_, _)
            )
        })
    }

    /// The keys of every place-rooted field term (`PlaceField`/`PlaceFieldLen`)
    /// naming `place` — invalidated when `place` is rebound.
    pub(crate) fn place_field_keys(&self, place: Place) -> Vec<u32> {
        self.keys.keys_where(
            |t| matches!(t, Term::PlaceField(p, _) | Term::PlaceFieldLen(p, _) if *p == place),
        )
    }

    /// The keys of every interned `ContainerSize` term — the set a call
    /// invalidates wholesale (a container may be mutated through an alias), the
    /// call then re-asserting only the refined per-arg effects.
    pub(crate) fn container_size_keys(&self) -> Vec<u32> {
        self.keys
            .keys_where(|t| matches!(t, Term::ContainerSize(_)))
    }

    /// The keys of every interned physical array length (`Len`) — the terms an
    /// element count can never drive below zero, whatever else is known.
    pub(crate) fn array_length_keys(&self) -> Vec<u32> {
        self.keys.keys_where(|t| matches!(t, Term::Len(_)))
    }

    /// The keys of every interned **upper-bound** term — a physical buffer
    /// length (`Len` / `FieldLen` / `PlaceFieldLen`) or a logical container size
    /// (`ContainerSize`). These are the right-hand sides an index is proven
    /// `< bound` against; the loop-header merge pins each `binding − bound`
    /// relation over *this* set so a transitive `idx < len` (or `idx < size`)
    /// survives the sparse join, regardless of which flavour of length it is.
    pub(crate) fn bound_keys(&self) -> Vec<u32> {
        self.keys.keys_where(|t| {
            matches!(
                t,
                Term::Len(_)
                    | Term::FieldLen(_)
                    | Term::PlaceFieldLen(_, _)
                    | Term::ContainerSize(_)
            )
        })
    }

    /// The interned field terms (`Field` / `FieldLen`) plus the zero key — the
    /// terms a class invariant is stated over, in key order so inference is
    /// reproducible.
    pub(crate) fn field_terms(&self) -> Vec<Term> {
        self.keys
            .keys_where(|t| matches!(t, Term::Field(_) | Term::FieldLen(_) | Term::Zero))
            .into_iter()
            .filter_map(|k| self.keys.term(k).copied())
            .collect()
    }

    /// The interned keys a store invalidates. A term never interned
    /// contributes no key.
    ///
    /// `classes` says which objects a field store can reach; without it, every
    /// object can, which kills more and keeps more checks.
    pub(crate) fn kill_keys(&self, written: Overwrite, classes: Option<&FieldClasses>) -> Vec<u32> {
        let reaches = |slot: FieldSlot, rooting: Rooting| {
            classes.is_none_or(|classes| classes.may_reach(slot.origin, rooting))
        };
        match written {
            Overwrite::Binding(binding) => self.binding_kill_keys(binding),
            Overwrite::Field(slot) => self.keys.keys_where(|t| match t {
                Term::Field(i) | Term::FieldLen(i) => {
                    *i == slot.index && reaches(slot, Rooting::SelfRooted)
                }
                Term::PlaceField(place, i) | Term::PlaceFieldLen(place, i) => {
                    *i == slot.index && reaches(slot, Rooting::Place(*place))
                }
                // A size accessor returns one field: which one is the class's
                // business, so any reachable store may have changed it.
                Term::ContainerSize(place) => reaches(slot, Rooting::Place(*place)),
                Term::Zero | Term::Local(_) | Term::Param(_) | Term::Len(_) => false,
            }),
            Overwrite::AnyField => self.keys.keys_where(|t| match t {
                Term::Field(_)
                | Term::FieldLen(_)
                | Term::PlaceField(_, _)
                | Term::PlaceFieldLen(_, _)
                | Term::ContainerSize(_) => true,
                Term::Zero | Term::Local(_) | Term::Param(_) | Term::Len(_) => false,
            }),
        }
    }

    /// The interned keys a write to `binding` invalidates: the binding's own
    /// term and the `Len` term of the array it may name (a rebind changes the
    /// array's length too).
    fn binding_kill_keys(&self, binding: Term) -> Vec<u32> {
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
            // The place-rooted twin: a store into `place.f` moves that field's
            // buffer length as well.
            Term::PlaceField(place, idx) => vec![Term::PlaceFieldLen(place, idx)],
            Term::Zero
            | Term::Len(_)
            | Term::FieldLen(_)
            | Term::ContainerSize(_)
            | Term::PlaceFieldLen(_, _) => Vec::new(),
        };
        // A rebind of a bare place also invalidates every field-rooted term of
        // that place (`arr = other` drops `arr.count`, `arr.data.length`, …).
        let place = match binding {
            Term::Local(id) => Some(Place::Local(id)),
            Term::Param(id) => Some(Place::Param(id)),
            _ => None,
        };
        iter::once(binding)
            .chain(related)
            .filter_map(|t| self.get(t))
            .chain(place.into_iter().flat_map(|p| self.place_field_keys(p)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Eight terms whose mint order is deliberately not their natural order,
    /// so a table that answered from a hash map would answer in neither.
    fn eight_term_map() -> KeyMap {
        let mut m = KeyMap::new();
        for t in [
            Term::Len(Place::Local(LocalId::new(7))),
            Term::Local(LocalId::new(3)),
            Term::FieldLen(FieldIndex::new(2)),
            Term::Param(ParamId::new(1)),
            Term::ContainerSize(Place::Param(ParamId::new(4))),
            Term::Field(FieldIndex::new(9)),
            Term::Local(LocalId::new(0)),
            Term::PlaceField(Place::Local(LocalId::new(5)), FieldIndex::new(6)),
        ] {
            m.intern(t).expect("eight terms fit under REL_MAX_KEYS");
        }
        m
    }

    /// Key `0` is κ0 before any term is seen: the domain reads `i >= 0` as the
    /// edge `κ0 - i <= 0`, so a table whose sentinel were minted like any other
    /// term would silently relate non-negativity to whatever came first.
    #[test]
    fn test_key_map_zero_term_holds_the_sentinel_key() {
        let m = KeyMap::new();
        assert_eq!(m.get(Term::Zero), Some(0));
    }

    /// `all_keys` answers in ascending key order. The transfers that enumerate
    /// it run under a hop budget, which makes the enumeration order observable
    /// in the analysis's own output — so a hash-ordered answer would let two
    /// runs over identical input disagree. Interning nine distinct terms makes
    /// an accidentally-ascending hash order vanishingly unlikely.
    #[test]
    fn test_key_map_all_keys_are_ascending() {
        let keys = eight_term_map().all_keys();
        assert_eq!(keys, (0..9).collect::<Vec<u32>>());
    }

    /// The by-shape queries share that property: they are the same enumeration
    /// filtered, so ordering must not depend on which filter ran.
    #[test]
    fn test_key_map_shape_queries_are_ascending_and_disjoint() {
        let m = eight_term_map();
        for q in [m.binding_keys(), m.field_keys(), m.bound_keys()] {
            let mut sorted = q.clone();
            sorted.sort_unstable();
            assert_eq!(q, sorted, "query answered out of key order");
        }
        // `Local(3)`, `Param(1)`, `Local(0)` — the bare bindings, and nothing
        // else: a length or a container size is a bound, never a binding.
        assert_eq!(m.binding_keys().len(), 3);
    }

    /// A term minted past the cap is refused rather than aliased onto an
    /// existing key: the conservative direction, since an unkeyable term is
    /// never related and its accesses keep their bounds check.
    #[test]
    fn test_key_map_intern_refuses_past_the_cap() {
        let mut m = KeyMap::new();
        let mut minted = 1; // the sentinel
        for i in 0..axle_common::limits::REL_MAX_KEYS as u32 + 8 {
            if m.intern(Term::Local(LocalId::new(i))).is_some() {
                minted += 1;
            }
        }
        assert_eq!(minted, limits::REL_MAX_KEYS);
        assert_eq!(m.intern(Term::Field(FieldIndex::new(1))), None);
    }

    /// Field `index` of the class every fixture place is typed against.
    pub(super) fn slot(index: u32) -> FieldSlot {
        FieldSlot {
            origin: axle_hir_core::ids::TypeId::new(1),
            index: FieldIndex::new(index),
        }
    }

    /// A map holding, for field index 0, every rooting of the field, two
    /// container sizes, and the terms a field store must leave alone.
    fn field_map() -> (KeyMap, Vec<(Term, bool)>) {
        let killed_by_field_zero = [
            (Term::Field(FieldIndex::new(0)), true),
            (Term::FieldLen(FieldIndex::new(0)), true),
            (
                Term::PlaceField(Place::Local(LocalId::new(7)), FieldIndex::new(0)),
                true,
            ),
            (
                Term::PlaceFieldLen(Place::Local(LocalId::new(7)), FieldIndex::new(0)),
                true,
            ),
            (
                Term::PlaceField(Place::Param(ParamId::new(2)), FieldIndex::new(0)),
                true,
            ),
            (Term::ContainerSize(Place::Local(LocalId::new(7))), true),
            (Term::ContainerSize(Place::Param(ParamId::new(2))), true),
            (Term::Field(FieldIndex::new(1)), false),
            (
                Term::PlaceField(Place::Local(LocalId::new(7)), FieldIndex::new(1)),
                false,
            ),
            (Term::Local(LocalId::new(9)), false),
            (Term::Param(ParamId::new(2)), false),
            (Term::Len(Place::Local(LocalId::new(7))), false),
        ];
        let mut m = KeyMap::new();
        for (t, _) in killed_by_field_zero {
            m.intern(t).expect("twelve terms fit under REL_MAX_KEYS");
        }
        (m, killed_by_field_zero.to_vec())
    }

    /// A store into field 0 reaches every term over field 0, whatever place it
    /// is rooted at, and every container size: the receiver may be any object,
    /// and a size accessor returns a field. Only those.
    #[test]
    fn test_kill_keys_field_store_kills_every_rooting_of_the_field_and_every_size() {
        let (m, expect) = field_map();
        let killed = m.kill_keys(Overwrite::Field(slot(0)), None);
        for (t, dies) in expect {
            let key = m.get(t).expect("interned above");
            assert_eq!(killed.contains(&key), dies, "{t:?}");
        }
    }

    /// A store through a pointer reaches every field term and every size, and
    /// leaves the bindings and the physical array lengths.
    #[test]
    fn test_kill_keys_pointer_store_kills_every_field_and_size_term() {
        let (m, expect) = field_map();
        let killed = m.kill_keys(Overwrite::AnyField, None);
        for (t, _) in expect {
            let key = m.get(t).expect("interned above");
            let field_or_size = !matches!(t, Term::Local(_) | Term::Param(_) | Term::Len(_));
            assert_eq!(killed.contains(&key), field_or_size, "{t:?}");
        }
    }

    /// Rebinding a place drops its own terms and the terms rooted at it, and
    /// leaves another place's field.
    #[test]
    fn test_kill_keys_binding_store_kills_the_place_and_its_rooted_terms() {
        let (m, _) = field_map();
        let killed = m.kill_keys(Overwrite::Binding(Term::Local(LocalId::new(7))), None);
        let dies = [
            Term::PlaceField(Place::Local(LocalId::new(7)), FieldIndex::new(0)),
            Term::PlaceFieldLen(Place::Local(LocalId::new(7)), FieldIndex::new(0)),
            Term::PlaceField(Place::Local(LocalId::new(7)), FieldIndex::new(1)),
            Term::ContainerSize(Place::Local(LocalId::new(7))),
            Term::Len(Place::Local(LocalId::new(7))),
        ];
        for t in dies {
            assert!(killed.contains(&m.get(t).expect("interned")), "{t:?}");
        }
        let lives = m
            .get(Term::PlaceField(
                Place::Param(ParamId::new(2)),
                FieldIndex::new(0),
            ))
            .expect("interned");
        assert!(!killed.contains(&lives));
    }
}
