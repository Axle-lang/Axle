//! Induction algebra — what an index is worth on each iteration of a loop nest,
//! and when one check before the nest stands for a guard on every access.
//!
//! Pure, language-agnostic mechanism (L0, R-09). Keys are the caller's own
//! opaque values; nothing here knows what a loop, an array or a trap is.
//!
//! - [`poly`] — [`Poly`], sparse integer polynomials over opaque keys: the
//!   canonical value of a loop-invariant expression, so two spellings of one
//!   value compare equal.
//! - [`recurrence`] — [`Recurrence`], `invariant + Σ stride · j`: the value of
//!   an induction, a cursor bumped once per iteration, or any index built from
//!   them by `+`, `−`, a literal factor or a literal shift.
//! - [`span`] — the range a group of such indices covers over the nest
//!   ([`covered_range`]), and the conditions under which wrapping machine
//!   arithmetic leaves every formed index equal to its true value, so a single
//!   precheck neither loses a trap nor invents one ([`wrap_exact_limit`]), and
//!   the door a consumer admits a group through ([`admit`]).
//!
//! Every operation is checked: an overflow, a degree past the cap or a
//! stride that is not literal answers `None`, which a caller reads as "no
//! canonical form" and keeps its guards.

pub mod poly;
pub mod recurrence;
pub mod span;

pub use poly::{Monomial, Poly};
pub use recurrence::{LevelId, Recurrence};
pub use span::{admit, covered_range, span_width, wrap_exact_limit, SpanLevel, SpanRefusal};
