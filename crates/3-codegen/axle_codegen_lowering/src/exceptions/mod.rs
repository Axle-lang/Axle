//! Exception-related statement lowering — `throw` and `try/catch`.
//!
//! Axle's model is **polling**, not LLVM-EH: a direct throw inside a `try` body
//! is caught by compile-time class-id comparison, and a throw escaping through
//! a call is stashed in a thread-local by `__axle_throw` and picked up by the
//! check the site emits after every call whose callee can raise — a probe of
//! that slot, or, for a callee whose signature carries the failure, the tag in
//! the value it just returned. No `invoke` / `landingpad` is emitted, which is
//! what makes the model Windows-MSVC-compatible; the design page owns why, and
//! the re-open condition for strict LLVM-EH.
//!
//! - **finally { F }** runs on every exit path. The two normal-completion edges
//!   (try fall-through and each catch fall-through) route through one shared
//!   `finally` block that runs `F` then branches to the merge point, and the
//!   rethrow tail emits `F` inline. A `return`, `break` or `continue` that
//!   crosses the `try` carries its own copy of `F` in the HIR, under the
//!   `LeaveTry` that [`leave_try`] lowers.
//!
//! [`try_catch`] orchestrates a `try / catch`; each sibling's `//!` says what it
//! owns.

mod caught_object;
pub(super) mod dispatch;
mod exit_release;
pub(super) mod finally;
mod leave_try;
pub(super) mod post_call_check;
pub(super) mod throw;
pub(super) mod try_catch;
pub(super) mod try_layout;
pub(super) mod unwind;
mod unwind_arm;
mod unwind_route;

#[cfg(test)]
mod tests;

// Surface read by the expression and statement dispatchers and `calls::lower_call`.
pub(crate) use leave_try::lower_leave_try;
pub(crate) use post_call_check::{emit_polled_unwind_check, emit_polled_unwind_check_abandoning};
pub(crate) use post_call_check::{emit_post_call_unwind_check, RaisedFailure};
pub(crate) use throw::lower_throw;
pub(crate) use try_catch::lower_try_catch;
// `unwind::emit_unwind_terminator` is visible to the crate from its own module.
