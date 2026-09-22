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

use core::time::Duration;
use std::cell::Cell;
use std::os::raw;

use axle_common::abi;

use crate::exception::native_throw::NativeCapture;
use crate::{exception, marshal, refcount};

/// How to release a coroutine's **result** value when `axle_future_cancel`
/// drops a resolved `Future<T>` before its single `await` consumes it — the
/// one payload with no in-body `drop_insertion` cleanup (see the module doc
/// of [`super::consume`]). Stamped from the async fn's logical return type
/// at `axle_coro_create` time (`coro_create.rs::result_drop_descriptor`);
/// the runtime reads it off the `Done` entry, never re-derives it.
///
/// The `Shared`/`Owned` variants carry the class destructor resolved by
/// codegen at the same call site (`None` when the class has none) — a raw
/// `extern "C" fn(*mut u8)` pointer, the same calling convention every other
/// codegen↔runtime function-pointer crossing already uses (the resume fn,
/// the spawn thunk). Function pointers are inherently `Send`/`Sync` (a plain
/// address), so no extra bound is needed to carry one into [`CoroTask`] /
/// `TaskEntry::Done`.
#[derive(Clone, Copy)]
pub(crate) enum ResultDrop {
    /// A plain value (a scalar `i64`, or a shape not yet classified this
    /// way — an array or other composite `Future<T>` result): nothing to
    /// release. Leak-safe, never a double-free.
    None,
    /// `result` is an owned `AxleString` pointer (`Future<string>`).
    String,
    /// `result` is a `Shared<T>` strong pointer (`Future<Shared<T>>`).
    Shared(Option<extern "C" fn(*mut u8)>),
    /// `result` is a single owned heap object pointer (`Future<T>` for a
    /// plain class `T`).
    Owned(Option<extern "C" fn(*mut u8)>),
}

impl ResultDrop {
    /// The kind a descriptor's `i64` discriminant names, with the class
    /// destructor codegen resolved beside it.
    ///
    /// The one place the ABI word becomes a kind — read by the frame teardown,
    /// which walks a descriptor of them, where `axle_coro_create` receives the
    /// result's pair as two arguments. An unknown discriminant is
    /// [`Self::None`]: a runtime paired with a newer codegen leaks rather than
    /// dispatching on a number it cannot interpret.
    pub(crate) fn from_abi(kind: i64, dtor: Option<extern "C" fn(*mut u8)>) -> Self {
        match kind {
            abi::ASYNC_DROP_STRING => Self::String,
            abi::ASYNC_DROP_SHARED => Self::Shared(dtor),
            abi::ASYNC_DROP_OWNED => Self::Owned(dtor),
            _ => Self::None,
        }
    }

    /// Release `result` (the raw `i64` the resume function returned)
    /// exactly once, dispatching on the classification codegen stamped at
    /// creation. Every branch's underlying primitive is null-safe
    /// (`axle_string_free`, `axle_refcount_decrement`, a `ptr.is_null()`
    /// guard before the libc free), so a `Done` result still holding its
    /// zero-init sentinel — never assigned because the machine threw before
    /// reaching its `return` — is a harmless no-op rather than a stray free.
    ///
    /// # Safety
    /// `result` must be the exact value a completed resume function
    /// returned for this entry, and this must be the *only* call that will
    /// ever observe it: the caller removes the `Done` entry from the task
    /// table under the lock before calling this, so a concurrent `await` or
    /// a second `cancel` can never race it (each consumption verb takes the
    /// entry at most once — see `TaskTable::remove`).
    pub(crate) unsafe fn release(self, result: i64) {
        match self {
            ResultDrop::None => {}
            ResultDrop::String => {
                // SAFETY: `result` is the owned `AxleString` pointer a
                // `Future<string>` resume fn returned; `axle_string_free` is
                // null-safe and header-aware.
                unsafe {
                    marshal::axle_string_free(result as *const raw::c_char);
                }
            }
            ResultDrop::Shared(dtor) => {
                let ptr = result as *mut u8;
                // `axle_refcount_decrement` null-checks internally and
                // returns `1` only on the strong count's last drop.
                if refcount::axle_refcount_decrement(ptr) == 1 {
                    // `dtor` is the class's `__dtor(self)` codegen resolved
                    // for this exact class at `axle_coro_create` time — a
                    // safe `extern "C" fn(*mut u8)` value, calling it needs
                    // no `unsafe` of its own. `ptr` is non-null (the
                    // decrement just proved the block is still live) and
                    // owns a live payload until this call.
                    if let Some(dtor) = dtor {
                        dtor(ptr);
                    }
                    refcount::axle_shared_free(ptr);
                }
            }
            ResultDrop::Owned(dtor) => {
                let ptr = result as *mut u8;
                if !ptr.is_null() {
                    // Same contract as the `Shared` arm: `dtor` is the
                    // resolved class destructor, a safe fn-pointer call.
                    if let Some(dtor) = dtor {
                        dtor(ptr);
                    }
                    // SAFETY: `ptr` is the raw `malloc` allocation a
                    // `HeapOwned<T>`-returning resume fn produced (no
                    // `[capacity|length]` header, unlike an array), freed
                    // exactly once under the same contract as this whole
                    // method (see the `# Safety` section above).
                    unsafe { libc::free(ptr as *mut libc::c_void) };
                }
            }
        }
    }
}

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
    /// Codegen descriptor (rodata): one `{ offset, kind, dtor }` entry per
    /// owned frame field, walked by
    /// [`crate::spawn_args::teardown_coro_frame`] on completion/exception/cancel.
    pub(crate) frame_drops: *const u8,
    pub(crate) frame_drop_count: i64,
    /// How this coroutine's *result* (the `i64` its resume fn returns on
    /// completion) must be released — see [`ResultDrop`]. Stamped by
    /// codegen from the async fn's logical return type. Carried into the
    /// `Done` entry so `axle_future_cancel` can release the result value; a
    /// normal `await` consumes it instead. Distinct from `frame_drops`,
    /// which covers the *frame's* owned fields, not the result.
    pub(crate) result_drop: ResultDrop,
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
    /// `native_capture` is `None` (a user heap exception, independently
    /// owned). For a native throw it aliases the per-thread placeholder and
    /// must not be re-thrown directly — `native_capture` carries the data.
    pub(crate) ptr: *mut u8,
    pub(crate) class_id: u32,
    /// `Some(capture)` when the exception was native-thrown: an owned copy of
    /// its message and of the class name it was reported under, both taken at
    /// capture so a later native throw on the same thread cannot overwrite the
    /// shared per-thread cells this would otherwise alias. `None` for a user
    /// heap exception (re-thrown via `ptr`).
    pub(crate) native_capture: Option<NativeCapture>,
}

impl StashedException {
    /// Release a **discarded** capture — one that will never be re-stashed or
    /// handed to a catch binding (an `Async::all` non-first child, a cancelled
    /// resolved-with-exception future). This is the single final owner, so it
    /// frees the thrown object exactly once.
    ///
    /// A user heap exception (`native_capture == None`) owns its `ptr`
    /// independently and is freed. A native throw's `ptr` aliases the
    /// per-thread placeholder (never heap) and owns only its `native_capture`
    /// copy, which drops with `self` — nothing to free.
    ///
    /// # Safety
    /// `self` must be genuinely abandoned: not re-stashed
    /// ([`super::super::consume::restash_exception`]) and not delivered to a
    /// catch. Calling this on a capture that is also re-stashed would free a
    /// pointer the live exception slot still owns.
    pub(crate) unsafe fn discard(self) {
        if self.native_capture.is_none() {
            // SAFETY: a heap exception object, independently owned; freed once
            // here as the abandoned capture's sole owner. `free_exception` is
            // additionally null- and placeholder-guarded.
            unsafe { exception::free_exception(self.ptr) };
        }
    }
}

// SAFETY: a `StashedException` is moved (never copied) from the throwing
// machine's completion to its single awaiter, so no two threads hold it at
// once. `native_capture` is an owned `NativeCapture` — its `message: Vec<u8>`
// and `class_name: Option<String>` are both copies, independent of any
// thread-local;
// `ptr` is only dereferenced on the heap-exception path, where the object is
// independently owned and outlives the throw→catch window.
unsafe impl Send for StashedException {}

thread_local! {
    /// Handle of the coroutine the scheduler is currently resuming
    /// (`0` = none). Lets [`super::axle_future_is_done`] attribute a
    /// `false` re-entry-guard check to the right machine.
    pub static RESUMING: Cell<i64> = const { Cell::new(0) };
    /// The handle the in-flight resume last found *not* done at a re-entry
    /// guard — the dependency to park the machine on. Reset by the scheduler
    /// before each resume, read after.
    pub static PARK_DEP: Cell<i64> = const { Cell::new(0) };
}
