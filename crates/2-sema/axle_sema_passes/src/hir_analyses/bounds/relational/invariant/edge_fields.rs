//! Which fields an invariant edge names.
//!
//! Every gate of the class-invariant tiers withdraws an edge by the field it
//! names: a field a method rebinds, one written from outside the class, one
//! whose address escapes. They all read the field off an edge through here, so
//! a term kind that names a field is decided once.

use std::collections::HashSet;

use axle_hir_core::positions::FieldIndex;

use super::InvEdge;
use crate::hir_analyses::relational::domain::terms::Term;

/// The field index a `Field` / `FieldLen` term names.
fn field_index(term: Term) -> Option<FieldIndex> {
    match term {
        Term::Field(index) | Term::FieldLen(index) => Some(index),
        Term::Zero
        | Term::Local(_)
        | Term::Param(_)
        | Term::Len(_)
        | Term::ContainerSize(_)
        | Term::PlaceField(_, _)
        | Term::PlaceFieldLen(_, _) => None,
    }
}

/// The fields the two endpoints of `edge` name.
fn fields_of(edge: InvEdge) -> impl Iterator<Item = FieldIndex> {
    let (hi, lo, _) = edge;
    [field_index(hi), field_index(lo)].into_iter().flatten()
}

/// `true` when either endpoint of `edge` names a field in `fields`.
pub(super) fn edge_names_field(edge: InvEdge, fields: &HashSet<FieldIndex>) -> bool {
    fields_of(edge).any(|index| fields.contains(&index))
}

/// The field indices an invariant edge set names.
pub(super) fn invariant_fields(edges: &[InvEdge]) -> HashSet<FieldIndex> {
    edges.iter().copied().flat_map(fields_of).collect()
}

/// The fields an edge set proves positive (`>= 1`): the `Field(f)` of a
/// `(Zero, Field(f), c ≤ -1)` edge.
///
/// The bound guard is load-bearing. A `(Zero, Field(f), +c)` edge states a
/// *ceiling*, not a floor, so admitting it would name a field the set never
/// proved `>= 1`, and the two readers (the grow-precondition discharge of the
/// verification and of the published invariant) would then disagree on which
/// fields are positive.
pub(super) fn positive_fields(edges: &[InvEdge]) -> HashSet<FieldIndex> {
    edges
        .iter()
        .filter_map(|&(hi, lo, c)| match (hi, lo) {
            (Term::Zero, Term::Field(field)) if c <= -1 => Some(field),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{LocalId, ParamId};

    use super::*;

    const CAP: FieldIndex = FieldIndex::new(0);
    const LEN: FieldIndex = FieldIndex::new(1);
    const DATA: FieldIndex = FieldIndex::new(2);

    fn fields(indices: &[FieldIndex]) -> HashSet<FieldIndex> {
        indices.iter().copied().collect()
    }

    #[test]
    fn test_edge_names_field_reads_both_endpoints() {
        let edge = (Term::Field(LEN), Term::Field(CAP), 0);
        assert!(edge_names_field(edge, &fields(&[LEN])));
        assert!(edge_names_field(edge, &fields(&[CAP])));
        assert!(!edge_names_field(edge, &fields(&[DATA])));
    }

    #[test]
    fn test_edge_names_field_reads_a_field_length_as_its_field() {
        let edge = (Term::FieldLen(DATA), Term::Field(CAP), 0);
        assert!(edge_names_field(edge, &fields(&[DATA])));
    }

    #[test]
    fn test_edge_names_field_of_an_edge_between_non_fields_is_false() {
        let edge = (Term::Local(LocalId::new(1)), Term::Zero, 0);
        assert!(!edge_names_field(edge, &fields(&[CAP, LEN, DATA])));
    }

    #[test]
    fn test_edge_names_field_against_no_field_is_false() {
        let edge = (Term::Field(LEN), Term::Field(CAP), 0);
        assert!(!edge_names_field(edge, &HashSet::new()));
    }

    #[test]
    fn test_invariant_fields_collects_every_named_field_once() {
        let edges = [
            (Term::Field(LEN), Term::Field(CAP), 0),
            (Term::FieldLen(DATA), Term::Field(CAP), 0),
            (Term::Zero, Term::Field(CAP), -1),
            (
                Term::Param(ParamId::new(7)),
                Term::Local(LocalId::new(3)),
                4,
            ),
        ];
        assert_eq!(invariant_fields(&edges), fields(&[CAP, LEN, DATA]));
    }

    #[test]
    fn test_invariant_fields_of_no_edge_is_empty() {
        assert!(invariant_fields(&[]).is_empty());
    }

    #[test]
    fn test_positive_fields_takes_a_floor_of_at_least_one() {
        let edges = [(Term::Zero, Term::Field(CAP), -1)];
        assert_eq!(positive_fields(&edges), fields(&[CAP]));
    }

    #[test]
    fn test_positive_fields_refuses_a_floor_of_zero() {
        let edges = [(Term::Zero, Term::Field(CAP), 0)];
        assert!(positive_fields(&edges).is_empty());
    }

    #[test]
    fn test_positive_fields_refuses_a_ceiling() {
        // `0 − cap ≤ 5` says `cap ≥ −5`: nothing about `cap ≥ 1`.
        let edges = [(Term::Zero, Term::Field(CAP), 5)];
        assert!(positive_fields(&edges).is_empty());
    }

    #[test]
    fn test_positive_fields_refuses_the_reversed_edge_and_a_field_length() {
        let edges = [
            (Term::Field(CAP), Term::Zero, -1),
            (Term::Zero, Term::FieldLen(DATA), -1),
            (Term::Field(LEN), Term::Field(CAP), -1),
        ];
        assert!(positive_fields(&edges).is_empty());
    }
}
