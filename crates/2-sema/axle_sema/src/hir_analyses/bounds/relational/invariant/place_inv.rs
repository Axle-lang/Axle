//! Place-rooted class-invariant translation.
//!
//! A verified class invariant is proven over `self`-rooted `Field` terms; the
//! consuming `run` loop instantiates it onto a *parameter* of the same class by
//! rewriting every `Field`/`FieldLen` term to the corresponding place-rooted
//! `PlaceField`/`PlaceFieldLen` — so the relation proven over `self.count <=
//! self.data.length` seeds `arr.count <= arr.data.length` for a parameter `arr`.
//! Pure term rewriting, no state; kept apart so the module entry point stays
//! within the production-line cap.

use crate::hir_analyses::relational::invariant::InvEdge;
use crate::hir_analyses::relational::terms::{Place, Term};

/// Translate a self-rooted class-invariant edge onto a `place` — `Field(x)` →
/// `PlaceField(place, x)`, `FieldLen(x)` → `PlaceFieldLen(place, x)`, `Zero`
/// unchanged — so the invariant proven over `self` seeds the same relation over
/// a parameter of the same class (`arr.count <= arr.data.length`).
pub(crate) fn place_invariant_edge((hi, lo, c): InvEdge, place: Place) -> InvEdge {
    (place_term(hi, place), place_term(lo, place), c)
}

fn place_term(t: Term, place: Place) -> Term {
    match t {
        Term::Field(x) => Term::PlaceField(place, x),
        Term::FieldLen(x) => Term::PlaceFieldLen(place, x),
        other => other,
    }
}
