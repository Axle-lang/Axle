//! Late-pass read-only checkers — they walk the lowered HIR and
//! emit diagnostics without mutating the program shape.
//!
//! Each submodule owns one diagnostic family:
//!
//! - [`exception_check`] — `E0005` uncaught throw / catch type
//!   coverage.
//! - [`flow`] — `E0001` missing-return, `E0008/E0013`
//!   break/continue-outside-loop, `E0009` bare-return-from-non-void,
//!   bool-condition arity.
//! - [`ownership`] — `E0280/E0281` consume / mutate, plus the
//!   flow-sensitive `E0501..E0508` family gated by
//!   `--check-flow-ownership`.
//! - [`range_check`] — `E0517` for-of/for-in over a non-Range
//!   iterable.
//! - [`return_type`] — return-type assignability against the
//!   function's declared return.

pub mod exception_check;
pub mod flow;
pub mod ownership;
pub mod range_check;
pub mod return_type;
