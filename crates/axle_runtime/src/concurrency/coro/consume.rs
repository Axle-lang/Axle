//! Coroutine consumption verbs — the `await` side of the event loop.
//!
//! Three `extern "C"` entry points:
//!
//! | Symbol | Behaviour |
//! |---|---|
//! | `axle_coro_await` | Drive the event loop until `handle` resolves; return the widened result. |
//! | `axle_future_wait_for` | Drive until resolved **or** deadline hit; `true` = resolved. |
//! | `axle_future_cancel` | Drop an unfinished future; frame shell freed. |
//!
//! [`axle_future_is_done`] (the non-driving readiness peek) lives in `mod.rs`
//! because it is also called from `axle_coro_create`'s re-entry guard path.

use axle_common::lang::exception_name as exception_class_name;
use std::time::{Duration, Instant};

use crate::coro_round::run_one_round;
use crate::coro_scheduler::{park_idle, park_idle_until};
use crate::task_table::TaskEntry;
use crate::thread::tasks;

/// Outcome of one consumption attempt on a handle.
pub(super) enum Consume {
    Value(i64),
    Pending,
    Missing,
    WrongVerb,
}

/// Non-blocking consumption attempt. Returns:
/// - `Value(v)` when the handle has a ready result to hand off.
/// - `Pending` when the handle exists but isn't ready.
/// - `Missing` when the handle is absent (unknown or already consumed).
/// - `WrongVerb` when the handle belongs to an OS thread (must use `.join()`).
pub(super) fn try_consume(handle: i64) -> Consume {
    let mut map = tasks().lock();
    match map.get(&handle) {
        Some(TaskEntry::Done { .. }) => {
            // `await` consumes `result` — ownership transfers to the caller,
            // which frees it. `result_owns_string` only matters on the
            // *cancel* path (`axle_future_cancel`), so ignore it here.
            let Some(TaskEntry::Done {
                result, exception, ..
            }) = map.remove(&handle)
            else {
                return Consume::Missing;
            };
            drop(map);
            if let Some(exc) = exception {
                // SAFETY: re-stash on the consuming thread. A native throw is
                // rebuilt from its owned message snapshot (the placeholder it
                // aliased may have been overwritten since capture); a heap
                // exception object is independently owned and re-thrown as-is.
                unsafe {
                    match &exc.native_message {
                        Some(bytes) => crate::exception::restash_native(bytes, exc.class_id),
                        None => crate::exception::__axle_throw(exc.ptr, exc.class_id),
                    }
                }
                return Consume::Value(0);
            }
            Consume::Value(result)
        }
        Some(TaskEntry::Timer { deadline }) => {
            if Instant::now() >= *deadline {
                map.remove(&handle);
                Consume::Value(0)
            } else {
                Consume::Pending
            }
        }
        Some(TaskEntry::Offload(slot)) => {
            if !slot.is_finished() {
                return Consume::Pending;
            }
            let Some(TaskEntry::Offload(slot)) = map.remove(&handle) else {
                return Consume::Missing;
            };
            drop(map);
            let Some(outcome) = slot.take() else {
                // `is_finished()` was observed true under the same map lock
                // just above, and a slot is published at most once (see
                // `crate::coro::OffloadSlot`) — unreachable in practice.
                // Answer like a vanished handle rather than panicking.
                return Consume::Missing;
            };
            if let Some((class, message)) = outcome.error {
                crate::marshal::raise(&class, &message);
                return Consume::Value(0);
            }
            Consume::Value(outcome.result)
        }
        Some(TaskEntry::Io(_)) | Some(TaskEntry::Coro(_)) => Consume::Pending,
        Some(TaskEntry::Thread(_)) => Consume::WrongVerb,
        None => Consume::Missing,
    }
}

/// Drive the event loop until `handle` resolves and return its widened result.
/// One-shot; wrong-verb (thread) and consumed handles raise
/// `IllegalStateException`.
///
/// # Safety
///
/// `handle` must come from [`super::axle_coro_create`] /
/// [`super::axle_timer_create`] / [`crate::coro::register_io`].
#[no_mangle]
pub unsafe extern "C" fn axle_coro_await(handle: i64) -> i64 {
    loop {
        match try_consume(handle) {
            Consume::Value(v) => return v,
            Consume::WrongVerb => {
                crate::marshal::raise(
                    exception_class_name::ILLEGAL_STATE,
                    "axle_coro_await: handle is a thread Task — use `.join()`, not `await`",
                );
                return 0;
            }
            Consume::Missing => {
                crate::marshal::raise(
                    exception_class_name::ILLEGAL_STATE,
                    "axle_coro_await: unknown or already-awaited handle",
                );
                return 0;
            }
            Consume::Pending => {}
        }
        if !run_one_round() {
            park_idle();
        }
    }
}

/// Drive the event loop until `handle` resolves or `ms` milliseconds elapse.
/// `true` = resolved (a subsequent [`axle_coro_await`] returns instantly);
/// `false` = deadline hit, handle untouched.
///
/// # Safety
///
/// Same contract as [`axle_coro_await`].
#[no_mangle]
pub unsafe extern "C" fn axle_future_wait_for(handle: i64, ms: i64) -> bool {
    let deadline = Instant::now() + Duration::from_millis(ms.max(0) as u64);
    loop {
        if super::axle_future_is_done(handle) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        if !run_one_round() {
            park_idle_until(deadline);
        }
    }
}

/// Drop an unfinished future: the entry is removed and a coroutine's frame
/// shell is freed (field contents are not destructed — the documented
/// cancellation limitation). Consuming the handle afterwards raises like any
/// double-consume. No-op on a missing handle.
///
/// # Safety
///
/// `handle` must not be a coroutine currently being resumed.
#[no_mangle]
pub unsafe extern "C" fn axle_future_cancel(handle: i64) {
    // Decide and remove under the lock, then release it *before* tearing the
    // frame down: the teardown frees owned strings + the frame shell (libc
    // calls that must not run under the task-table lock), and the table is
    // never observed mid-cancel. A coroutine being resumed right now owns its
    // frame for the duration of that resume — leave it so the scheduler, not
    // the cancel, frees it exactly once. A thread cannot be cancelled — leave
    // it untouched.
    let removed = {
        let mut table = tasks().lock();
        match table.get(&handle) {
            Some(TaskEntry::Coro(c)) if c.running => return,
            Some(TaskEntry::Thread(_)) => return,
            _ => table.remove(&handle),
        }
    };
    // Lock released. A removed `Coro` frees its frame here; a dropped `Io`
    // releases its resources through its own `Drop`, a detached offload runs
    // on with nobody to consume it — all handled by `removed` going out of
    // scope. A `Done` whose result is an owned string (`Future<string>`) is
    // the one payload with no `Drop`: `await` would have consumed it, but
    // `cancel` discards it, so free the buffer here or it leaks.
    match removed {
        Some(TaskEntry::Coro(c)) => crate::thread::teardown_coro_frame(
            c.frame,
            c.frame_size,
            c.owned_str_offsets,
            c.owned_str_count,
        ),
        Some(TaskEntry::Done {
            result,
            result_owns_string: true,
            ..
        }) => {
            // SAFETY: `result` is the owned `AxleString` pointer the resume
            // fn returned for a resolved `Future<string>`; `axle_string_free`
            // is null-safe and header-aware. The entry was removed under the
            // lock, so this frees exactly once.
            unsafe {
                crate::marshal::axle_string_free(result as *const std::os::raw::c_char);
            }
        }
        _ => {}
    }
}
