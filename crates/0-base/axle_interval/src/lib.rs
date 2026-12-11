//! Layer: L0 — Kernel — language-agnostic mechanism.
//! Depends on: axle_common (L1).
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
//! - `lattice` — [`Interval`], its constructors and predicates, join / meet /
//!   widening.
//! - `endpoint` — arithmetic on one endpoint, saturating with ∓∞ absorbing
//!   ([`sat_add`], [`sat_sub`]).
//! - `transfers`, `bitwise`, `convert`, `cell`, `trip` — the transfer
//!   functions, one family per file, each a further `impl Interval`.
//! - [`arith_fit`] — the window obligation: does a value, or the result of
//!   `+ − × neg`, stay inside the window its type gives it.

#![forbid(unsafe_code)]

pub mod arith_fit;
mod bitwise;
mod cell;
mod convert;
mod endpoint;
mod lattice;
mod transfers;
mod trip;

#[cfg(test)]
mod soundness_tests;
#[cfg(test)]
mod tests;

pub use convert::{IntConversion, OutOfRange};
pub use endpoint::{sat_add, sat_sub};
pub use lattice::{Interval, NEG_INF, POS_INF};
pub use trip::{trip_ceiling, RangeInclusion};
