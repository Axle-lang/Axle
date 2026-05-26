//! Late-pass read-only checkers — they walk the lowered HIR and
//! emit diagnostics without mutating the program shape.
//!
//! Each submodule owns one diagnostic family:
//!
//! - [`closeable_check`] — `E0511` resource leak (a `Closeable`
//!   local that never observed a `close()` call).
//! - [`exception_check`] — `E0005` uncaught throw / catch type
//!   coverage.
//! - [`flow`] — `E0001` missing-return, `E0008/E0013`
//!   break/continue-outside-loop, `E0009` bare-return-from-non-void,
//!   bool-condition arity.
//! - [`ownership`] — `E0281` mut-never-mutated plus the
//!   unconditional flow-sensitive `E0501..E0508` family
//!   (use-after-consume / -borrow / -free, conditional consume,
//!   refcount imbalance). The counter-based `E0280` is retired in
//!   favour of the branch-aware E0501.
//! - [`range_check`] — `E0517` for-of/for-in over a non-Range
//!   iterable.
//! - [`return_type`] — return-type assignability against the
//!   function's declared return.

pub mod closeable_check;
pub mod double_await;
pub mod exception_check;
pub mod flow;
pub mod main_present;
pub mod ownership;
pub mod range_check;
pub mod return_type;
pub mod unsupported_features;
