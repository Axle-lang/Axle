//! Bounds-check elision — which `arr[i]` was *proven* in range, and by what
//! argument.
//!
//! Four systems, each admitting a shape the previous cannot: `range` folds
//! per-value intervals, `bounds_dom` reuses a dominating identical guard,
//! `bounds_redundancy` a dominating affine offset, `relational` a difference
//! chain over a runtime length. All four write only [`Elided`]; an access none
//! proves keeps its guard. `accessor_coalesce` is the odd one out: it proves
//! nothing, and instead opens a bounded-read call under a `??` into the
//! callee's own guard, so the check that stays is not wrapped in a nullable.
//!
//! [`Elided`]: axle_hir::BoundsCheckPolicy::Elided

pub(crate) mod accessor_coalesce;
pub(crate) mod bounds_dom;
pub(crate) mod bounds_redundancy;
pub(crate) mod narrowing_roundtrip;
pub(crate) mod range;
pub(crate) mod relational;
