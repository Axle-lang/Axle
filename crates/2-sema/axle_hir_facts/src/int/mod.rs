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
//! - [`const_eval`] — the one value an expression is known to hold, which
//!   exists only because it is [`transfers`] that answers for the computed
//!   nodes: a value derived by a second evaluator is a value derived twice.
//!
//! # Direction of conservatism
//!
//! Widening a proven interval only declines an elision. **Narrowing** one past
//! what the machine holds licenses a guard's removal for a value that needs it:
//! with `x : i8` in `[0, 127]`, the mathematical interval of `x + 100` is
//! `[100, 227]` and the register holds `-29`. A bound that excludes the value it
//! bounds is not a wider bound, so every transfer refits and an unknown width
//! answers ⊤ rather than a computed range.

pub mod const_eval;
pub mod transfers;
pub mod ty_range;
