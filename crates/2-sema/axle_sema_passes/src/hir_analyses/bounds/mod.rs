//! Bounds-check elision — which `arr[i]` was *proven* in range, and by what
//! argument.
//!
//! Four systems, each admitting a shape the previous cannot: `range` folds
//! per-value intervals, `bounds_dom` reuses a dominating identical guard,
//! `bounds_redundancy` a dominating affine offset, `relational` a difference
//! chain over a runtime length. All four write only [`Elided`]; an access none
//! proves keeps its guard.
//!
//! `accessor_coalesce` is the odd one out: it proves nothing, and instead opens
//! a bounded-read call under a `??` into the callee's own guard, so the check
//! that stays is not wrapped in a nullable.
//!
//! [`Elided`]: axle_hir_core::verdict::BoundsCheckPolicy::Elided

//! The bounds-check elision analyses. Each one proves a stamp
//! (`BoundsCheckPolicy::Elided`, or a retargeted accessor) from a different
//! premise.
//!
//! | Module | Premise |
//! |---|---|
//! | `range` | the value of the index, as an interval |
//! | `relational` | the difference between two bounds, as a dataflow fact |
//! | `bounds_dom` | a guard already ran on every path to the access |
//! | `bounds_redundancy` | an earlier dominating guard on the same base covers `i + k` |
//! | `accessor_coalesce` | a bounded read whose fault guard a relational proof discharges |
//! | `narrowing_roundtrip` | a `as i32 as i64` round trip under a proven fit |
//! | `affine` | the shared `base + offset` shape the relational and redundancy passes read |

pub(crate) mod accessor_coalesce;
pub(crate) mod affine;
pub(crate) mod bounds_dom;
pub(crate) mod bounds_redundancy;
pub(crate) mod narrowing_roundtrip;
pub(crate) mod range;
pub(crate) mod relational;

#[cfg(test)]
mod adversarial_tests;
