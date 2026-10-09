//! The concurrency checks — the async / task family.
//!
//! [`async_check`] gates the shapes an `async fn` body may not contain and
//! what a launch may hand across; [`double_await`] rejects a second
//! consumption of a `Future` handle; [`closure_capture`] rejects a capturing
//! closure crossing a `spawn` / `async` boundary. [`type_reach`] answers what
//! a launched value can hold, for the two of them that ask. All read one
//! handle model.

pub mod async_check;
pub mod closure_capture;
pub mod double_await;
pub(crate) mod type_reach;
