//! Integer values: the window a type allows, what an operator does to one, and
//! the value an expression is known to hold.
//!
//! The bridge between Axle's integer types and operators and the kernel's
//! [`Interval`](axle_sema_kernel::interval::Interval) domain. Every half has
//! to agree with the others and with the machine, and the disagreement is not
//! visible when it happens:
//!
//! - [`ty_range`] — which machine integer a [`HirType`](axle_hir::HirType) is,
//!   hence the window a value of it may occupy, and the refit of a computed
//!   interval back into that window.
//! - [`transfers`] — the interval each Axle arithmetic and bitwise operator
//!   produces, refit through [`ty_range`] at every step.
//! - [`const_eval`] — the one value an expression is known to hold, computed
//!   the way the machine computes it. It is a *fold* and not a bound, so it
//!   needs the value the register ends up with rather than a range containing
//!   it: a wrapped product has a value, and the interval that bounds it is ⊤.
//!   The two answer different questions, which is why both exist.
//!
//! - [`bounded_slots`] — the declared windows of the slots a body never writes:
//!   the one kind of integer fact that is true wherever a read is moved to.
//!
//! # Which way it errs
//!
//! Widening a proven interval only declines an elision. **Narrowing** one past
//! what the machine holds licenses a guard's removal for a value that needs it:
//! with `x : i8` in `[0, 127]`, the mathematical interval of `x + 100` is
//! `[100, 227]` and the register holds `-29`. A bound that excludes the value it
//! bounds is not a wider bound, so every transfer refits and an unknown width
//! answers ⊤ rather than a computed range.
//!
//! [`const_eval`] runs the other way, because it answers a number rather than a
//! bound: a computed node folds to the value the instruction leaves behind,
//! wrap included, and only the shapes the machine cannot execute at all — a
//! division by zero, a shift past the width — decline. A fold that copied the
//! transfers' refusal to wrap would report "no number" for an expression that
//! has one, which is the same disagreement at the other end.

pub mod bounded_slots;
pub mod const_eval;
pub mod transfers;
pub mod ty_range;
