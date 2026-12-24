//! The concurrency checks — launches, handles and closures.
//!
//! [`launch_check`] gates what a launch may hand across and what its handle may
//! outlive; [`double_await`] rejects a second
//! consumption of a `Future` handle; [`closure_capture`] rejects a capturing
//! closure crossing a `spawn` or living in a machine. [`type_reach`] answers what
//! a launched value can hold, for the two of them that ask; [`handle_origins`]
//! traces which launches a handle local holds, for the lent-launch gate here
//! and the exception coverage of `exceptions`. All read one handle model.

pub(crate) mod closure_capture;
pub(crate) mod double_await;
pub(in crate::hir_checks) mod handle_origins;
pub(crate) mod launch_check;
pub(crate) mod type_reach;
