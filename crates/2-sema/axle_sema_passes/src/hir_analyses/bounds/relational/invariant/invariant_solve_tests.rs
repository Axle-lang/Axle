//! The exit-state readers of the class-invariant tiers, over hand-built stores.

use axle_hir_core::ids::ParamId;
use axle_hir_core::positions::FieldIndex;

use axle_common::IntKind;
use axle_interval::Interval;

use axle_sema_kernel::relational::TypeWindows;

use super::{build_dbc, field_edges};
use crate::hir_analyses::relational::domain::terms::{KeyMap, Term};

#[test]
fn test_field_edges_extracts_a_transitive_field_relation() {
    // Intern cap=Field(0), mask=Field(1); relate them transitively through a
    // constructor argument Param(1): mask == cap − 1.
    let mut keys = KeyMap::new();
    let (cap, mask, n) = (
        Term::Field(FieldIndex::new(0)),
        Term::Field(FieldIndex::new(1)),
        Term::Param(ParamId::new(1)),
    );
    let d = build_dbc(
        &mut keys,
        &[
            (cap, n, 0),   // cap − n ≤ 0
            (n, cap, 0),   // n − cap ≤ 0   (cap == n)
            (mask, n, -1), // mask − n ≤ −1
            (n, mask, 1),  // n − mask ≤ 1  (mask == n − 1)
        ],
    );
    let edges = field_edges(&keys, &d, &TypeWindows::new(Term::Zero));
    // Only field↔field pairs are kept; the transitive `mask − cap ≤ −1` is
    // among them (queried, not stored — `n` is not a field term).
    assert!(
        edges.contains(&(mask, cap, -1)),
        "mask == cap − 1 must be extracted transitively: {edges:?}"
    );
    // The Param intermediary is never itself an invariant endpoint.
    assert!(
        edges.iter().all(|&(hi, lo, _)| hi != n && lo != n),
        "a non-field term must not appear in an invariant edge"
    );
}

/// A relation the type windows already prove holds at every node, so it is no
/// invariant of the class; a tighter one between the same fields is kept.
#[test]
fn test_field_edges_drops_a_relation_the_type_windows_imply() {
    let mut keys = KeyMap::new();
    let (cap, mask) = (
        Term::Field(FieldIndex::new(0)),
        Term::Field(FieldIndex::new(1)),
    );
    let type_max = IntKind::I64.max();
    let d = build_dbc(&mut keys, &[(mask, cap, -1), (cap, Term::Zero, type_max)]);
    let mut windows = TypeWindows::new(Term::Zero);
    windows.note(cap, Interval::of_kind(IntKind::I64));
    windows.note(mask, Interval::of_kind(IntKind::I64));

    let edges = field_edges(&keys, &d, &windows);

    assert!(edges.contains(&(mask, cap, -1)), "{edges:?}");
    assert!(
        !edges.contains(&(cap, Term::Zero, type_max)),
        "a bound the type alone gives must not become a candidate: {edges:?}"
    );
}
