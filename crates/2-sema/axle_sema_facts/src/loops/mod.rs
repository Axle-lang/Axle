//! Loop facts: the counted shape of a loop, the locals its body moves by a
//! fixed step, and the canonical value an index takes across a loop nest.
//!
//! - [`counted`] — the one recogniser of a counted `for-of`, `while` and C-style
//!   `for` ([`counted::CountedShape`]), raw: the induction, its first value, its
//!   limit, its step, and the types a consumer needs to judge whether it wraps.
//!   A C-style `for` counting down is a [`counted::CountedFor`], which names its
//!   direction.
//! - [`cursor`] — cursors (a local stepped once per iteration: `c += k`,
//!   `buf[c++]`) and derived locals (one initialiser per iteration).
//! - [`canon`] — the canonical recurrence of an index over the nest's counters
//!   and invariant places ([`canon::Canonicalizer`]), with the integer kinds of
//!   the nodes that carry its movement.
//!
//! The algebra underneath is the kernel's ([`axle_sema_kernel::induction`]);
//! the decisions — which loops to hoist, which widths to trust — are the
//! consumer's.
//!
//! # Which way it errs
//!
//! Each fact is reported only when the shape is exactly the one described:
//! an extra write, an `&`, a branch around an increment or an operation with
//! no ring meaning answers `None`, and the consumer keeps what it would keep
//! for an unrecognised loop.

pub mod canon;
pub mod counted;
pub mod cursor;

#[cfg(test)]
mod tests;
