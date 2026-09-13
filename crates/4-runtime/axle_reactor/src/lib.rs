//! Layer: L3 — Infrastructure — concrete implementations and driver-shared tools.
//! Depends on: nothing in the workspace — a leaf over `polling`, which is what
//! lets `axle_runtime` name no crate that reaches `std`.
//!
//! The IO readiness reactor: the async event loop's "which pending IO is
//! ready?" answered by the operating system's own event queue.
//!
//! # Why this is a crate and not a module of `axle_runtime`
//!
//! Two reasons, and the second is the one that made it move.
//!
//! **A staticlib bundles one object per crate, and the linker includes
//! objects.** That is the same argument `axle_tls` makes: a program that names
//! no `axle_reactor_*` symbol links none of this.
//!
//! **And it is the whole of `axle_runtime`'s dependency on `std`.** The
//! runtime is being taken to `#![no_std]` so that a compiled Axle program
//! carries no Rust standard library — no panic hook, no DWARF backtrace
//! reader, no symbol demangler, none of which a stripped binary can use.
//! `polling` reaches `std`, so as long as it sat in the runtime's dependency
//! graph the runtime could never get there. Reached across a C boundary
//! instead, by symbol, it is invisible to that graph.
//!
//! The same boundary makes the queue **swappable**: replacing `polling` with a
//! hand-written epoll / kqueue / IOCP changes this crate and not one line of
//! the runtime.
//!
//! # Entry / exit invariants
//!
//! Entry: every function here is an `extern "C"` entry point reached from
//! `axle_runtime::io_poller` on the thread that owns the queue. Handles are
//! the caller's, live for the call, and disarmed before they are closed.
//!
//! Exit: **every answer is total.** Nothing here panics, raises, or unwinds —
//! a panic crossing a C boundary is undefined behaviour, and the operating
//! system's refusals (no descriptor for a queue, a handle it will not accept)
//! are answers the caller must be able to act on. A refusal is
//! [`REACTOR_UNWATCHED`], and the caller settles the future rather than
//! parking it on a notification that cannot come.

mod platform;
mod queue;
mod slot;

use std::slice;
use std::time::Duration;

use queue::Watch;

/// A raw socket handle as it crosses the C boundary.
///
/// `i64` on both platforms, wide enough for a Unix `RawFd` (an `i32`, so
/// sign-extended and negative for the invalid one) and for a Windows
/// `RawSocket` (a `u64` whose values in practice fit). One spelling means the
/// runtime's declarations need no `cfg`, which is the point of a C seam.
pub type RawSocket = i64;

/// [`axle_reactor_arm`] / [`axle_reactor_rearm`]: the queue holds a
/// registration, and a readiness event will name the key.
pub const REACTOR_WATCHING: i32 = 1;

/// [`axle_reactor_arm`] / [`axle_reactor_rearm`]: nothing watches the handle.
/// The caller settles the future — see [`queue::Watch`] for why that is an
/// obligation and not a diagnostic.
pub const REACTOR_UNWATCHED: i32 = 0;

/// The verdict as it crosses the boundary.
fn code_of(watch: Watch) -> i32 {
    match watch {
        Watch::Watching => REACTOR_WATCHING,
        Watch::Unwatched => REACTOR_UNWATCHED,
    }
}

/// Register `socket` for a single readiness notification, tagged `key`.
///
/// `writable` selects the direction: non-zero watches writability (connect,
/// send), zero watches readability (accept, recv).
///
/// Answers [`REACTOR_WATCHING`] or [`REACTOR_UNWATCHED`].
#[no_mangle]
pub extern "C" fn axle_reactor_arm(key: i64, socket: RawSocket, writable: i32) -> i32 {
    code_of(queue::arm(key, socket, writable != 0))
}

/// Re-point `socket`'s registration after a oneshot fired without completing
/// the operation. Same answers as [`axle_reactor_arm`].
#[no_mangle]
pub extern "C" fn axle_reactor_rearm(key: i64, socket: RawSocket, writable: i32) -> i32 {
    code_of(queue::rearm(key, socket, writable != 0))
}

/// Drop `socket`'s registration — the operation settled or was cancelled.
/// Idempotent.
#[no_mangle]
pub extern "C" fn axle_reactor_disarm(socket: RawSocket) {
    queue::disarm(socket);
}

/// Forget a registration the queue already dropped on its own, after a
/// re-point it refused. Distinct from [`axle_reactor_disarm`] because the
/// delete that would key that one's bookkeeping fails here too.
#[no_mangle]
pub extern "C" fn axle_reactor_forget_dropped(socket: RawSocket) {
    queue::forget_dropped(socket);
}

/// Non-zero while at least one registration is live on this thread's queue.
///
/// The driver waits on the queue only then; otherwise it sleeps against a
/// timer or blocks on an offload.
#[no_mangle]
pub extern "C" fn axle_reactor_has_armed() -> i32 {
    i32::from(queue::has_armed())
}

/// Block up to `timeout_nanos` for registered IO to become ready, writing each
/// ready key into `out` and answering how many were written.
///
/// Writes at most `cap` keys and never more than the queue reports ready. A
/// negative or zero `cap`, or a null `out`, asks the operating system for
/// nothing and answers `0`: the registrations are oneshot, so a notification
/// with nowhere to go is one that never comes again, and not asking is the
/// only honest way to have none.
///
/// # Safety
///
/// `out` must be null, or point at `cap` writable, aligned `i64`s that stay
/// valid for the call.
#[no_mangle]
pub unsafe extern "C" fn axle_reactor_wait(timeout_nanos: u64, out: *mut i64, cap: i64) -> i64 {
    let Ok(cap) = usize::try_from(cap) else {
        return 0;
    };
    if out.is_null() || cap == 0 {
        return 0;
    }
    // SAFETY: the caller's obligation above — `cap` writable, aligned `i64`s,
    // live for the call, and this borrow ends with it.
    let buffer = unsafe { slice::from_raw_parts_mut(out, cap) };
    queue::wait(Duration::from_nanos(timeout_nanos), buffer) as i64
}

/// Close this thread's queue and release its event buffer.
///
/// Called from the runtime's thread teardown — the explicit stand-in for the
/// destructor the thread-locals here deliberately do not have (see
/// [`slot`]). A thread that never armed a handle has neither to release.
#[no_mangle]
pub extern "C" fn axle_reactor_teardown() {
    queue::teardown();
}

#[cfg(test)]
mod tests {
    use std::ptr;

    use super::*;

    /// The two verdicts are distinct and neither is a value the caller could
    /// mistake for a count — they cross as an `i32` and are read by equality.
    #[test]
    fn test_watch_codes_are_distinct() {
        assert_ne!(REACTOR_WATCHING, REACTOR_UNWATCHED);
        assert_eq!(code_of(Watch::Watching), REACTOR_WATCHING);
        assert_eq!(code_of(Watch::Unwatched), REACTOR_UNWATCHED);
    }

    /// A null buffer is a caller asking for nothing, not a fault: answering
    /// `0` without touching the queue is what keeps the entry point total.
    #[test]
    fn test_wait_with_a_null_buffer_answers_zero() {
        // SAFETY: null is the documented "ask for nothing" form.
        assert_eq!(unsafe { axle_reactor_wait(0, ptr::null_mut(), 8) }, 0);
    }

    /// And so is a non-positive capacity, from either direction — a negative
    /// one is a caller's arithmetic that went wrong, and reading it as a huge
    /// unsigned length is how that becomes a buffer overrun.
    #[test]
    fn test_wait_with_a_non_positive_capacity_answers_zero() {
        let mut out = [0i64; 4];
        // SAFETY: `out` is live; the capacities are the ones under test.
        unsafe {
            assert_eq!(axle_reactor_wait(0, out.as_mut_ptr(), 0), 0);
            assert_eq!(axle_reactor_wait(0, out.as_mut_ptr(), -1), 0);
        }
    }

    /// An untouched thread reports nothing armed, and its teardown is a no-op.
    #[test]
    fn test_an_untouched_thread_has_nothing_armed() {
        axle_reactor_teardown();
        assert_eq!(axle_reactor_has_armed(), 0);
    }
}
