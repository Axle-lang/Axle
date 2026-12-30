//! The **canonical interface key space** — the fixed layout every stored
//! interprocedural fact is written in.
//!
//! A procedure summary is a [`Dbc`](axle_sema_kernel::relational::Dbc) over its
//! *interface* keys — the param-rooted terms a caller can name at a call site by
//! substituting actuals. Nothing here is size-specific: an interface term is any
//! parameter, its physical length, or its logical size, plus κ0; **every**
//! difference relation among them survives into the summary, whether it is
//! `size < recv.size()`, `i < recv.length`, `off ≤ M`, or anything else. The
//! kernel's [`summarize`](axle_sema_kernel::relational::summarize) projects a
//! state onto these keys, and a consumer reads a relation back out by asking for
//! the key of the term it cares about.
//!
//! # The canonical key space
//!
//! A summary must outlive the [`KeyMap`] it was computed in: it is stashed on
//! the `HirProgram` for another function's analysis to read, and that function
//! interns its own terms in its own order. So the stored form is keyed by the
//! interface term's **position** in [`interface_terms`] — a layout derived from
//! the parameter count alone ([`canonical_key`] / [`canonical_term`]), identical
//! in every function. A stored `Dbc` is therefore self-describing: given the
//! callee's parameter count, any reader can say which relation an edge states.

use axle_hir_core::ids::ParamId;
use axle_hir_core::positions::FieldIndex;

use crate::hir_analyses::relational::domain::terms::{Place, Term};

/// How many interface terms each parameter contributes: itself, its physical
/// `Len`, its logical `ContainerSize`.
const TERMS_PER_PARAM: u32 = 3;

/// How many of the receiver's fields the interface carries, in each of the two
/// shapes (`self.<f>` and `(self.<f>).length`).
///
/// A receiver field is the term a class's own helpers state everything in:
/// `_reserve` guarantees `self.len + k <= self.cap`, `__growTo` is handed
/// `self.cap * factor`, and neither fact can cross a call boundary written only
/// over parameters. The count is a cap, not a property of any class — a field
/// index past it simply carries no interface fact, which costs a proof and
/// never soundness.
pub(crate) const RECEIVER_FIELDS: u32 = 8;

/// The first key of the parameter block. The receiver block sits **before** the
/// parameters, and deliberately: [`canonical_term`] decodes a stored key knowing
/// only the layout, and a receiver block placed after the parameters could not
/// be found without also knowing the callee's parameter count.
const PARAM_BASE: u32 = 1 + 2 * RECEIVER_FIELDS;

/// A function's interface terms — the param-rooted terms a caller can name at a
/// call site: each parameter, its physical length `Len`, its logical size
/// `ContainerSize`, plus κ0 (`Zero`) so non-negativity relations cross the
/// boundary. General: the summary carries every relation stated over these,
/// never only a size one. `Len` / `ContainerSize` of a non-container parameter
/// simply carry no fact, so listing them is harmless.
///
/// The order is the **canonical key layout** — index `i` here is the key
/// `i` in a stored summary (see [`canonical_key`]).
///
/// This is the layout's *definition*, kept as the oracle
/// [`canonical_key`] / [`canonical_term`] are checked against so the arithmetic
/// and the spec cannot drift. Production computes a key directly rather than
/// searching this list.
#[cfg(test)]
fn interface_terms(param_count: usize) -> Vec<Term> {
    let mut ts = vec![Term::Zero];
    ts.extend(carried_fields().map(Term::Field));
    ts.extend(carried_fields().map(Term::FieldLen));
    for i in (0..param_count as u32).map(ParamId::new) {
        ts.push(Term::Param(i));
        ts.push(Term::Len(Place::Param(i)));
        ts.push(Term::ContainerSize(Place::Param(i)));
    }
    ts
}

/// The canonical key of an interface `term` — its position in
/// [`interface_terms`], computed directly rather than by search.
///
/// [`None`] for a term that is not param-rooted (a local, a self field): those
/// are *internal*, and a summary that named one would reference something the
/// caller cannot see. Dropping them is what makes the projection sound.
pub(crate) fn canonical_key(term: Term) -> Option<u32> {
    match term {
        Term::Zero => Some(0),
        Term::Field(f) => Some(1 + carried_field(f)?),
        Term::FieldLen(f) => Some(1 + RECEIVER_FIELDS + carried_field(f)?),
        Term::Param(i) => Some(PARAM_BASE + TERMS_PER_PARAM * u32::from(i)),
        Term::Len(Place::Param(i)) => Some(PARAM_BASE + 1 + TERMS_PER_PARAM * u32::from(i)),
        Term::ContainerSize(Place::Param(i)) => {
            Some(PARAM_BASE + 2 + TERMS_PER_PARAM * u32::from(i))
        }
        _ => None,
    }
}

/// The number of a receiver field an interface carries, [`None`] for one past them.
fn carried_field(field: FieldIndex) -> Option<u32> {
    let number = u32::from(field);
    (number < RECEIVER_FIELDS).then_some(number)
}

/// The receiver fields an interface carries, in order.
pub(crate) fn carried_fields() -> impl Iterator<Item = FieldIndex> {
    FieldIndex::first(RECEIVER_FIELDS as usize)
}

/// One past the last canonical key a callee with `param_count` parameters can
/// produce — the range a consumer enumerates to walk a whole interface.
///
/// Lives here because it *is* the layout. A consumer that spells the stride
/// itself goes stale the moment the layout gains a term, and silently: the
/// keys past its own bound simply never match, so the facts stated over them
/// vanish instead of failing.
pub(crate) fn canonical_key_bound(param_count: usize) -> u32 {
    PARAM_BASE + TERMS_PER_PARAM * param_count as u32
}

/// Every canonical key rooted at the receiver — both shapes of every carried
/// field. The unit the receiver's own soundness gate forgets: a body that can
/// write `self` invalidates what was stated about all of it, not one field.
pub(crate) fn receiver_field_keys() -> Vec<u32> {
    (1..PARAM_BASE).collect()
}

/// Every canonical key rooted at parameter `i` — the parameter itself, its
/// length, its size. The unit a soundness gate forgets: when a body invalidates
/// a parameter (reassigns it, takes its address), *nothing* stated about it
/// survives, so the gate drops the whole group rather than one relation.
pub(crate) fn param_keys(i: ParamId) -> [u32; TERMS_PER_PARAM as usize] {
    let base = PARAM_BASE + TERMS_PER_PARAM * u32::from(i);
    [base, base + 1, base + 2]
}

/// The interface term a canonical `key` denotes — the inverse of
/// [`canonical_key`], so a reader can interpret a stored summary edge knowing
/// only the callee's parameter count — which is exactly what the whole-program
/// fixpoint does when it maps a stored summary edge onto a call site's actuals.
pub(crate) fn canonical_term(key: u32) -> Term {
    if key == 0 {
        return Term::Zero;
    }
    if key < 1 + RECEIVER_FIELDS {
        return Term::Field(FieldIndex::new(key - 1));
    }
    if key < PARAM_BASE {
        return Term::FieldLen(FieldIndex::new(key - 1 - RECEIVER_FIELDS));
    }
    let rel = key - PARAM_BASE;
    let i = ParamId::new(rel / TERMS_PER_PARAM);
    match rel % TERMS_PER_PARAM {
        0 => Term::Param(i),
        1 => Term::Len(Place::Param(i)),
        _ => Term::ContainerSize(Place::Param(i)),
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::LocalId;

    use super::*;
    use crate::hir_analyses::relational::interproc::size_effect::LengthTable;
    use crate::tests::analyze_code;
    /// The receiver field cap is a budget: a class whose recognised length
    /// accessor returns a field index at or past [`RECEIVER_FIELDS`] carries no
    /// interface fact for it, and [`canonical_key`] answers `None` with no
    /// diagnostic — the fact just vanishes. This runs the real stdlib through the
    /// recognition and asserts no recognised accessor sits past the cap, so a
    /// stdlib class that grows past the budget breaks the build instead of
    /// silently losing its size relation.
    #[test]
    fn test_every_recognised_length_accessor_field_fits_the_receiver_cap() {
        // A minimal use of a stdlib container, so its `.size()` accessor is
        // monomorphised into the program — an empty program leaves the generic
        // stdlib uninstantiated and the corpus would be empty (vacuous).
        const SRC: &str = r#"
use std::collections::arraylist::ArrayList;

fn main() : i32 {
    var a : ArrayList<i64> = new ArrayList<i64>();
    a.add(1);
    return a.size() as i32;
}
"#;
        let hir = analyze_code(SRC).expect("analyze");
        let table = LengthTable::build(&hir);
        assert!(
            !table.accessors().is_empty(),
            "the stdlib must expose at least one recognised length accessor (here \
             `ArrayList<i64>::size`), or this guard tests nothing"
        );
        for (fid, a) in table.accessors() {
            assert!(
                a.field < FieldIndex::new(RECEIVER_FIELDS),
                "length accessor `{fid:?}` returns field {}, past the \
                 {RECEIVER_FIELDS}-field receiver budget — its interface facts \
                 would be dropped without a diagnostic",
                a.field
            );
        }
    }

    #[test]
    fn test_interface_terms_covers_each_param_size_length_and_zero() {
        let ts = interface_terms(2);
        assert!(ts.contains(&Term::Zero));
        for i in 0..2 {
            assert!(ts.contains(&Term::Param(ParamId::new(i))));
            assert!(ts.contains(&Term::Len(Place::Param(ParamId::new(i)))));
            assert!(ts.contains(&Term::ContainerSize(Place::Param(ParamId::new(i)))));
        }
    }

    #[test]
    fn test_canonical_key_is_the_position_in_the_interface_term_list() {
        // The layout contract a stored summary depends on: an edge's key means
        // the same term in every function, derived from the parameter count
        // alone. Checked against `interface_terms` rather than restated, so the
        // two cannot drift.
        for param_count in 0..4 {
            for (position, term) in interface_terms(param_count).into_iter().enumerate() {
                assert_eq!(
                    canonical_key(term),
                    Some(position as u32),
                    "{term:?} at position {position}"
                );
            }
        }
    }

    #[test]
    fn test_the_key_bound_is_exactly_the_layout_s_width() {
        // The bound and the layout are one fact stated twice, so this is what
        // keeps them one. A consumer enumerates `0..bound` to walk an interface:
        // a bound that lags the layout drops the keys past it in silence, since
        // a key that never matches simply carries no relation.
        for param_count in 0..4 {
            assert_eq!(
                canonical_key_bound(param_count) as usize,
                interface_terms(param_count).len(),
                "the walk range must cover every key the layout produces"
            );
        }
    }

    #[test]
    fn test_canonical_term_round_trips_every_key() {
        // A reader interprets a stored summary knowing only the parameter count,
        // so the inverse must be exact for every key the layout can produce.
        for param_count in 0..4 {
            for (position, term) in interface_terms(param_count).into_iter().enumerate() {
                assert_eq!(canonical_term(position as u32), term);
            }
        }
    }

    #[test]
    fn test_a_term_the_caller_cannot_name_has_no_canonical_key() {
        // An internal term is not nameable by the caller, so a summary carrying one
        // would reference something the call site cannot see; dropping them is what
        // makes the projection sound. A *local*-rooted place is internal by
        // construction; a receiver field is named through the receiver it wrote.
        for internal in [
            Term::Local(LocalId::new(3)),
            Term::Len(Place::Local(LocalId::new(2))),
            Term::ContainerSize(Place::Local(LocalId::new(2))),
            Term::PlaceField(Place::Local(LocalId::new(0)), FieldIndex::new(1)),
            Term::PlaceFieldLen(Place::Local(LocalId::new(0)), FieldIndex::new(1)),
        ] {
            assert_eq!(canonical_key(internal), None, "{internal:?}");
        }
    }

    #[test]
    fn test_a_receiver_field_past_the_cap_carries_no_interface_fact() {
        // The cap is a budget, not a claim about any class. Past it the term is
        // simply not an interface term, which costs a proof; answering a key
        // would alias whatever sits at that position for another shape.
        assert_eq!(
            canonical_key(Term::Field(FieldIndex::new(RECEIVER_FIELDS))),
            None
        );
        assert_eq!(
            canonical_key(Term::FieldLen(FieldIndex::new(RECEIVER_FIELDS))),
            None
        );
        assert!(canonical_key(Term::Field(FieldIndex::new(RECEIVER_FIELDS - 1))).is_some());
        assert!(canonical_key(Term::FieldLen(FieldIndex::new(RECEIVER_FIELDS - 1))).is_some());
    }

    #[test]
    fn test_receiver_field_keys_is_the_whole_receiver_group_and_no_parameter_key() {
        // The unit the receiver's soundness gate forgets: both shapes of every
        // carried field, and nothing rooted at a parameter.
        let group = receiver_field_keys();
        for f in carried_fields() {
            for t in [Term::Field(f), Term::FieldLen(f)] {
                let k = canonical_key(t).expect("a carried field has a key");
                assert!(group.contains(&k), "{t:?} missing from the group");
            }
        }
        assert!(!group.contains(&0), "κ0 is shared, never forgotten");
        for i in 0..4u32 {
            assert!(
                param_keys(ParamId::new(i))
                    .iter()
                    .all(|k| !group.contains(k)),
                "the receiver group must not reach parameter {i}"
            );
        }
    }

    #[test]
    fn test_param_keys_is_exactly_that_parameter_s_group_and_groups_are_disjoint() {
        // The unit a soundness gate forgets. It must cover every key rooted at
        // the parameter (so nothing stated about an invalidated parameter
        // survives) and touch no other parameter's (so the gate does not drop
        // facts it has no reason to).
        for i in 0..3u32 {
            let group = param_keys(ParamId::new(i));
            for term in [
                Term::Param(ParamId::new(i)),
                Term::Len(Place::Param(ParamId::new(i))),
                Term::ContainerSize(Place::Param(ParamId::new(i))),
            ] {
                assert!(
                    group.contains(&canonical_key(term).expect("param-rooted")),
                    "{term:?} missing from param {i}'s group"
                );
            }
            assert!(
                !group.contains(&0),
                "κ0 is shared, never forgotten with a param"
            );
            for j in 0..3u32 {
                if i != j {
                    assert!(
                        param_keys(ParamId::new(j))
                            .iter()
                            .all(|k| !group.contains(k)),
                        "param {i} and {j} groups overlap"
                    );
                }
            }
        }
    }
}
