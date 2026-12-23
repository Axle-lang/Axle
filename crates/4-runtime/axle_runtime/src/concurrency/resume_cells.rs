//! The per-thread cells a coroutine resume reads, owned below both of the
//! modules that touch them.
//!
//! The coroutine engine writes and reads `RESUMING` and `PARK_DEP` around every
//! resume, and a task switch trades them with the parked copy a context carries
//! ([`crate::task::context_state::ContextState`]). Neither of those may own the
//! cells without the other naming it back, so they sit here, a leaf that names
//! nothing of the runtime. `CANCEL_REQUESTS` is the round's alone — written by
//! the cancel door, read by the round — and is not traded with a context.

use core::cell::Cell;

/// What [`RESUMING`] holds while no coroutine is being resumed: a handle is
/// never zero.
pub(crate) const NOT_RESUMING: i64 = 0;

/// What [`PARK_DEP`] holds when the resume found nothing to wait for.
pub(crate) const NO_DEPENDENCY: i64 = 0;

/// What [`PARK_DEP`] holds when the resume registered its machine on a
/// primitive's wait list: no handle, since the release wakes the machine by its
/// own. Handles are positive, so no dependency reads as this.
pub(crate) const PARKED_ON_WAIT_LIST: i64 = -1;

thread_local! {
    /// Handle of the coroutine the scheduler is currently resuming
    /// ([`NOT_RESUMING`] = none). Lets `axle_coro_is_done` attribute a `false`
    /// re-entry-guard check to the right machine.
    pub(crate) static RESUMING: Cell<i64> = const { Cell::new(NOT_RESUMING) };
    /// The handle the in-flight resume last found *not* done at a re-entry
    /// guard — the dependency to park the machine on — or
    /// [`PARKED_ON_WAIT_LIST`]. Reset by the scheduler before each resume, read
    /// after.
    pub(crate) static PARK_DEP: Cell<i64> = const { Cell::new(NO_DEPENDENCY) };
    /// How many cancels have landed on a coroutine the round was holding. Never
    /// reset: the round compares it against the value it saw at the start of a
    /// pass, so a change means a member of the batch may carry a request.
    pub(crate) static CANCEL_REQUESTS: Cell<u32> = const { Cell::new(0) };
}
