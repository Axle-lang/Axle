//! Core async runtime types shared across the coro sub-modules.
//!
//! - [`CoroTask`] — the live state-machine entry the event loop advances.
//! - [`StashedException`] — a captured in-flight exception carried from a
//!   throwing machine's completion to its awaiter's consumption.
//! - [`RESUMING`] / [`PARK_DEP`] — per-thread scheduler context cells the
//!   re-entry guard and the scheduler exchange without a lock.
//! - [`THREAD_POLL_TICK`] — the idle-park tick when only an OS-thread join
//!   (`Task<T>` from `spawn`) is pending (no readiness event to subscribe
//!   to). A pending blocking offload (`Future<T>`) does not use this tick —
//!   its worker pool wakes the park directly on completion, see
//!   `crate::coro::offload`.

use std::time::Duration;

/// Idle-park tick when the only pending dependency is an OS-thread join
/// (`Task<T>` from `spawn` — a join has no readiness event the loop can
/// subscribe to yet). A pending blocking offload (`Future<T>`) does not fall
/// back to this tick: its worker pool notifies the park directly on
/// completion, so the idle-park tick stretches to
/// `crate::coro_scheduler::MAX_PARK` instead while one is outstanding — see
/// `crate::coro::offload`.
pub const THREAD_POLL_TICK: Duration = Duration::from_micros(200);

/// One live coroutine: the state-machine resume function and the heap frame
/// it advances through.
pub struct CoroTask {
    /// `i64 (*mut u8)` state-machine function emitted by codegen.
    pub(crate) resume: extern "C" fn(*mut u8) -> i64,
    /// Heap frame (word 0 = `__state`). Owned by the task table.
    pub(crate) frame: *mut u8,
    /// Byte size of the frame, for the paired free.
    pub(crate) frame_size: i64,
    /// Codegen descriptor (rodata): byte-offsets + count of the frame's
    /// owned `AxleString` fields, freed by
    /// [`crate::thread::teardown_coro_frame`] on completion/exception/cancel.
    pub(crate) owned_str_offsets: *const i64,
    pub(crate) owned_str_count: i64,
    /// `true` when this coroutine's *result* (the `i64` its resume fn
    /// returns on completion) is an owned `AxleString` pointer — i.e. a
    /// `Future<string>`. Stamped by codegen from the async fn's element
    /// type. Carried into the `Done` entry so `axle_future_cancel` can free
    /// the result buffer; a normal `await` consumes it instead. Distinct
    /// from `owned_str_offsets`, which covers the *frame's* string fields.
    pub(crate) result_owns_string: bool,
    /// Re-entrancy guard: a machine being resumed must not be resumed again.
    pub(crate) running: bool,
    /// Dependency this machine is parked on (the handle its last re-entry
    /// guard found not done). `None` = runnable.
    pub(crate) blocked_on: Option<i64>,
}

// SAFETY: the task table hands each `CoroTask` to exactly one consumer —
// the thread that resumes it — and never aliases the raw frame / resume
// pointers across threads; they stay valid for the frame's lifetime, which
// the table owns.
unsafe impl Send for CoroTask {}

/// A captured in-flight exception, carried from the throwing machine's
/// completion to its awaiter's consumption.
pub struct StashedException {
    /// The thrown object pointer. Re-thrown verbatim **only** when
    /// `native_message` is `None` (a user heap exception, independently
    /// owned). For a native throw it aliases the per-thread placeholder and
    /// must not be re-thrown directly — `native_message` carries the data.
    pub(crate) ptr: *mut u8,
    pub(crate) class_id: u32,
    /// `Some(bytes)` when the exception was native-thrown: an owned copy of
    /// its message, taken at capture so a later native throw on the same
    /// thread cannot overwrite the shared placeholder this would otherwise
    /// alias. `None` for a user heap exception (re-thrown via `ptr`).
    pub(crate) native_message: Option<Vec<u8>>,
}

// SAFETY: a `StashedException` is moved (never copied) from the throwing
// machine's completion to its single awaiter, so no two threads hold it at
// once. `native_message` is an owned `Vec` (independent of any thread-local);
// `ptr` is only dereferenced on the heap-exception path, where the object is
// independently owned and outlives the throw→catch window.
unsafe impl Send for StashedException {}

thread_local! {
    /// Handle of the coroutine the scheduler is currently resuming
    /// (`0` = none). Lets [`super::axle_future_is_done`] attribute a
    /// `false` re-entry-guard check to the right machine.
    pub static RESUMING: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
    /// The handle the in-flight resume last found *not* done at a re-entry
    /// guard — the dependency to park the machine on. Reset by the scheduler
    /// before each resume, read after.
    pub static PARK_DEP: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}
