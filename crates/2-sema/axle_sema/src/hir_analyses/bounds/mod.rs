//! Bounds-check elision — which `arr[i]` was *proven* in range, and by what
//! argument.
//!
//! Four systems, each admitting a shape the previous cannot: `range` folds
//! per-value intervals, `bounds_dom` reuses a dominating identical guard,
//! `bounds_redundancy` a dominating affine offset, `relational` a difference
//! chain over a runtime length. All four write only [`Elided`]; an access none
//! proves keeps its guard.
//!
//! [`Elided`]: axle_hir::BoundsCheckPolicy::Elided

pub(crate) mod bounds_dom;
pub(crate) mod bounds_redundancy;
pub(crate) mod range;
pub(crate) mod relational;
