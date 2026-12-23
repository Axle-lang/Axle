//! `Future<T>` launch handles: which a frame abandons, and the statements a handle's
//! store adds around itself.
//!
//! Entry: a body that launches. Exit: a scope-exit `CancelFutureHandle` for each
//! abandoned handle, and a `NO_TASK_HANDLE` clearing after each store that hands one
//! over.

pub(super) mod abandoned;
mod relaunched;
pub(super) mod stores;
