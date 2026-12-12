//! Layer: L0 — Vocabulary — the integer interval algebra; depends only on `axle_common`.
//! Depends on: axle_common (L0).
//!
//! The integer interval domain — the abstract value a range analysis computes
//! and the program model stores.
//!
//! Pure, language-agnostic algebra (R-09): a bounded integer interval
//! `[lo, hi]` with ±∞ endpoints, its lattice operations (join / meet / the
//! **widening** that guarantees a loop fixpoint terminates and the
//! **narrowing** that recovers precision on the way down), the branch-narrowing
//! refinements a comparison edge applies (`< <= > >= == !=`), and the
//! integer-arithmetic transfer functions (`+ − × / & | ^ % << >>`, negation).
//!
//! A crate of its own because it has two kinds of reader and only one of them
//! runs an analysis. Sema's range analysis maps HIR expressions onto these transfers and
//! drives them to a fixpoint with the engines of `axle_sema_kernel`; the
//! program model stores a proven range on a node. A stored value must not
//! bring a pass scheduler with it, so the algebra sits below both and names
//! no Axle type.
//!
//! Endpoints are `i128`, wide enough to hold every machine-integer window this
//! compiler has — `u64::MAX` does not fit in an `i64`, and `i64::MIN` does not
//! fit in a `u64`, so nothing narrower would hold both. [`i128::MIN`] /
//! [`i128::MAX`] serve as the `∓∞` sentinels no real value collides with.
//!
//! All arithmetic **saturates** to those sentinels rather than wrapping — an
//! abstract bound that overflows i128 is simply "unbounded on that side", which
//! is sound (a superset of the concrete set).
//!
//! The one place the domain meets a *type* is [`Interval::of_kind`] and
//! [`Interval::fit_in`], which take an [`IntKind`] — width and signedness, no
//! Axle type — so the discipline "a bound that could wrap is not a bound" is
//! stated once here rather than re-derived by each caller.
//!
//! Modules:
//! - `lattice` — [`Interval`], its order (join / meet / widening), the
//!   saturating arithmetic on one endpoint ([`sat_add`], [`sat_sub`]) and the
//!   join of a storage cell's writers.
//! - `transfer` — what an integer operation does to an interval: arithmetic,
//!   bitwise and shift, conversion, narrowing and branch refinement.
//! - `obligation` — questions asked of proven intervals: [`arith_fit`] (does a
//!   result stay inside the window its type gives it) and [`trip_ceiling`]
//!   (how many iterations a counted range can yield).

#![forbid(unsafe_code)]

mod lattice;
mod obligation;
mod transfer;

#[cfg(test)]
mod tests;

pub use lattice::{sat_add, sat_sub, Interval, NEG_INF, POS_INF};
pub use obligation::{arith_fit, trip_ceiling, RangeInclusion};
pub use transfer::{IntConversion, OutOfRange};
