//! The concurrency checks — the async / task family.
//!
//! [`async_check`] gates the shapes an `async fn` body may not contain;
//! [`double_await`] rejects a second consumption of a `Task` / `Future`
//! handle; [`closure_capture`] rejects a capturing closure crossing a
//! `spawn` / `async` boundary. All three read one handle model.

pub mod async_check;
pub mod closure_capture;
pub mod double_await;
