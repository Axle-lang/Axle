//! The exit-state readers of the class-invariant tiers, over hand-built stores.

use super::{build_dbc, field_edges};
use crate::hir_analyses::relational::domain::terms::{KeyMap, Term};

#[test]
fn test_field_edges_extracts_a_transitive_field_relation() {
    // Intern cap=Field(0), mask=Field(1); relate them transitively through a
    // constructor argument Param(1): mask == cap − 1.
    let mut keys = KeyMap::new();
    let (cap, mask, n) = (Term::Field(0), Term::Field(1), Term::Param(1));
    let d = build_dbc(
        &mut keys,
        &[
            (cap, n, 0),   // cap − n ≤ 0
            (n, cap, 0),   // n − cap ≤ 0   (cap == n)
            (mask, n, -1), // mask − n ≤ −1
            (n, mask, 1),  // n − mask ≤ 1  (mask == n − 1)
        ],
    );
    let edges = field_edges(&keys, &d);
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
