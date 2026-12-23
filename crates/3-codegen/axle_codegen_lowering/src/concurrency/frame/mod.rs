//! The heap frame of a machine: what its creation allocates, and what the runtime
//! releases of it when nobody resumes it any more.
//!
//! [`coro_create`] fills the frame, [`drop_table`] describes its owned slots, and
//! [`result_release`] the value it may leave behind.

pub(super) mod array_drop;
pub(super) mod coro_create;
pub(super) mod drop_table;
pub(super) mod result_release;
