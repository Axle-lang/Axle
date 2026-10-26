//! Layer: L3 — Infrastructure — concrete implementations and driver-shared tools.
//! Depends on: nothing in the workspace at build time — a leaf over `polling`,
//! which is what lets `axle_runtime` name no crate that reaches `std`. Its tests
//! read `axle_common` to pin the exported spellings.
//!
//! The IO readiness reactor: the async event loop's "which pending IO is
//! ready?" answered by the operating system's own event queue.
//!
//! # Why this is a crate and not a module of `axle_runtime`
//!
//! Two reasons, and the second is the one that decides it.
//!
//! **A staticlib bundles one object per crate, and the linker includes
//! objects.** That is the same argument `axle_tls` makes: a program that names
//! no `axle_reactor_*` symbol links none of this.
//!
//! **And it would be `axle_runtime`'s one path into the half of `std` a
//! program must not carry.** The runtime keeps out of every compiled Axle
//! program the `std` modules that link the panic hook, the DWARF backtrace
//! reader and the symbol demangler — none of which a stripped binary can use —
//! and an `axle_internal_lint` rule holds that line. `polling` reaches them, so
//! in the runtime's dependency graph it would put them back. Reached across a
//! C boundary instead, by symbol, it is invisible to that graph.
//!
//! The same boundary makes the queue **swappable**: replacing `polling` with a
//! hand-written epoll / kqueue / IOCP changes this crate and not one line of
//! the runtime.
//!
//! # Entry / exit invariants
//!
//! Entry: every function here is an `extern "C"` entry point. The runtime's
//! `io_poller` reaches them all, on the thread that owns the queue; the stdlib
//! socket seam never calls them, it goes through the runtime's io entries: a
//! release drops the calling thread's registration, an abandon posts the close
//! to every event-loop thread so each settles what it armed. Handles are
//! the caller's, live for the call, and a descriptor's registration goes with
//! it: the runtime releases a settled operation's key as it settles, and the
//! whole registration before the descriptor is closed.
//!
//! Exit: **every answer is total.** Nothing here panics, raises, or unwinds —
//! a panic crossing a C boundary is undefined behaviour, and the operating
//! system's refusals (no descriptor for a queue, a handle it will not accept)
//! are answers the caller must be able to act on. A refusal is
//! [`REACTOR_UNWATCHED`], and the caller settles the future rather than
//! parking it on a notification that cannot come.

mod ids;
mod platform;
mod poller;
mod queue;
mod slot;
mod waiters;

use core::ffi::c_void;
use core::ptr;
use std::sync::Arc;
use std::time::Duration;

use polling::Poller;

use ids::{ReadyKey, SocketHandle};
use queue::Watch;
use waiters::Direction;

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
    code_of(queue::arm(
        ReadyKey(key),
        SocketHandle(socket),
        Direction::of_writable(writable),
    ))
}

/// Re-point `socket`'s registration after a oneshot fired without completing
/// the operation. Same answers as [`axle_reactor_arm`].
///
/// `key` must be one armed on `socket`; any other is refused. `writable` is
/// carried for the seam's shape and ignored: a held key keeps the direction it
/// armed with.
#[no_mangle]
pub extern "C" fn axle_reactor_rearm(key: i64, socket: RawSocket, _writable: i32) -> i32 {
    code_of(queue::rearm(ReadyKey(key), SocketHandle(socket)))
}

/// Drop `socket`'s registration — every key armed on it — once the descriptor
/// is abandoned as a whole. Idempotent.
#[no_mangle]
pub extern "C" fn axle_reactor_disarm(socket: RawSocket) {
    queue::disarm(SocketHandle(socket));
}

/// Drop **one** key's registration on `socket`: that operation settled or was
/// cancelled, and the descriptor keeps its other waiters.
///
/// The last key of a descriptor is what unregisters it — closer to
/// [`axle_reactor_disarm`], which abandons the whole set at once. Idempotent.
#[no_mangle]
pub extern "C" fn axle_reactor_disarm_key(key: i64, socket: RawSocket) {
    queue::disarm_key(ReadyKey(key), SocketHandle(socket));
}

/// Forget a registration the queue already dropped on its own, after a re-point
/// it refused, and hand the caller every key the descriptor still held.
///
/// The queue dropped the descriptor whole, so those keys are unwatched too: the
/// caller settles each, because readiness is the only thing that ever attempts a
/// pending IO future again. The answer is the count the descriptor held; the
/// keys are written and dropped only when `cap` holds all of them. A null `out`,
/// a negative `cap`, or one smaller than the count answers the count alone and
/// drops nothing, so the caller sizes its buffer from it and calls again.
///
/// Distinct from [`axle_reactor_disarm`] because the delete that would key that
/// one's bookkeeping fails here too.
///
/// # Safety
///
/// `out` must be null, or point at `cap` writable, aligned `i64`s that stay
/// valid for the call.
#[no_mangle]
pub unsafe extern "C" fn axle_reactor_forget_dropped(
    socket: RawSocket,
    out: *mut i64,
    cap: i64,
) -> i64 {
    let socket = SocketHandle(socket);
    if out.is_null() {
        return i64::try_from(queue::keys_armed_on(socket)).unwrap_or(i64::MAX);
    }
    let Ok(cap) = usize::try_from(cap) else {
        return i64::try_from(queue::keys_armed_on(socket)).unwrap_or(i64::MAX);
    };
    // SAFETY: the caller's obligation above — `cap` writable, aligned `i64`s,
    // live for the call, and this borrow ends with it.
    let buffer = unsafe { ReadyKey::slice_from_c(out, cap) };
    i64::try_from(queue::forget_dropped_into(socket, buffer)).unwrap_or(i64::MAX)
}

/// Non-zero while at least one registration is live on this thread's queue.
///
/// The driver waits on the queue only then; otherwise it sleeps against a
/// timer or blocks on an offload.
#[no_mangle]
pub extern "C" fn axle_reactor_has_armed() -> i32 {
    i32::from(queue::has_armed())
}

/// Whether this thread's queue still resolves `key` — its own waiter, or the
/// word a live registration is named by.
///
/// The question a round asks before filing a pending operation back: readiness
/// is the only thing that ever attempts one, so a key the queue no longer holds
/// is one no event will name, and the operation has to be settled instead of
/// parked again.
#[no_mangle]
pub extern "C" fn axle_reactor_is_armed(key: i64) -> i32 {
    i32::from(queue::is_armed(ReadyKey(key)))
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
    let buffer = unsafe { ReadyKey::slice_from_c(out, cap) };
    queue::wait(Duration::from_nanos(timeout_nanos), buffer) as i64
}

/// A handle another thread wakes this thread's [`axle_reactor_wait`] with, or
/// null when this thread has no queue. The caller owns one reference and gives
/// it back with [`axle_reactor_notifier_release`].
#[no_mangle]
pub extern "C" fn axle_reactor_notifier() -> *const c_void {
    poller::notifier().map_or(ptr::null(), |poller| Arc::into_raw(poller).cast())
}

/// Wake the wait `notifier` names: the one in progress, or — if none is — the
/// next, so a notify that lands before the wait begins is not lost.
///
/// A refused notify is not reported: the waiter's own timeout is what bounds it,
/// and there is nothing a caller could do but wait for that.
///
/// # Safety
///
/// `notifier` must be null, or a handle [`axle_reactor_notifier`] answered and
/// [`axle_reactor_notifier_release`] has not yet been given.
#[no_mangle]
pub unsafe extern "C" fn axle_reactor_notify(notifier: *const c_void) {
    // SAFETY: the caller's obligation above — a live reference this crate
    // handed out, so the queue behind it is open.
    if let Some(poller) = unsafe { notifier.cast::<Poller>().as_ref() } {
        let _ = poller.notify();
    }
}

/// Give back the reference [`axle_reactor_notifier`] handed out.
///
/// # Safety
///
/// `notifier` must be null, or a handle [`axle_reactor_notifier`] answered, and
/// each is released once.
#[no_mangle]
pub unsafe extern "C" fn axle_reactor_notifier_release(notifier: *const c_void) {
    if notifier.is_null() {
        return;
    }
    // SAFETY: the caller's obligation above — the pointer came from
    // `Arc::into_raw` in `axle_reactor_notifier` and is consumed here once.
    drop(unsafe { Arc::from_raw(notifier.cast::<Poller>()) });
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

    use axle_common::abi::reactor_symbol;

    use super::*;

    /// The exported spelling of an entry, taken from the function itself so a
    /// rename of either the function or the shared constant breaks the build.
    macro_rules! exported_name {
        ($entry:ident) => {{
            let _ = $entry;
            stringify!($entry)
        }};
    }

    #[test]
    fn test_every_exported_entry_is_spelled_as_its_abi_constant() {
        let exported = [
            (exported_name!(axle_reactor_arm), reactor_symbol::ARM),
            (exported_name!(axle_reactor_rearm), reactor_symbol::REARM),
            (exported_name!(axle_reactor_disarm), reactor_symbol::DISARM),
            (
                exported_name!(axle_reactor_disarm_key),
                reactor_symbol::DISARM_KEY,
            ),
            (
                exported_name!(axle_reactor_forget_dropped),
                reactor_symbol::FORGET_DROPPED,
            ),
            (
                exported_name!(axle_reactor_is_armed),
                reactor_symbol::IS_ARMED,
            ),
            (
                exported_name!(axle_reactor_has_armed),
                reactor_symbol::HAS_ARMED,
            ),
            (exported_name!(axle_reactor_wait), reactor_symbol::WAIT),
            (
                exported_name!(axle_reactor_teardown),
                reactor_symbol::TEARDOWN,
            ),
            (
                exported_name!(axle_reactor_notifier),
                reactor_symbol::NOTIFIER,
            ),
            (exported_name!(axle_reactor_notify), reactor_symbol::NOTIFY),
            (
                exported_name!(axle_reactor_notifier_release),
                reactor_symbol::NOTIFIER_RELEASE,
            ),
        ];
        for (spelled, constant) in exported {
            assert_eq!(spelled, constant);
        }
        let mut covered: Vec<&str> = exported.iter().map(|(_, constant)| *constant).collect();
        covered.sort_unstable();
        let mut all = reactor_symbol::ALL.to_vec();
        all.sort_unstable();
        assert_eq!(covered, all, "an entry is missing from the pinned set");
    }

    #[test]
    fn test_watch_verdicts_equal_the_abi_codes() {
        assert_eq!(REACTOR_WATCHING, reactor_symbol::WATCHING);
        assert_eq!(REACTOR_UNWATCHED, reactor_symbol::UNWATCHED);
    }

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

    /// A notify from another thread ends a wait long before its timeout: the
    /// one thing that lets a carrier parked on its queue hear of work that is
    /// not a descriptor.
    #[test]
    fn test_a_notify_from_another_thread_ends_a_wait_before_its_timeout() {
        let notifier = axle_reactor_notifier();
        assert!(!notifier.is_null(), "this thread opens a queue");
        let address = notifier as usize;
        let waker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            // SAFETY: the handle is released only after this thread is joined.
            unsafe { axle_reactor_notify(address as *const c_void) };
        });
        let mut out = [0i64; 4];
        let started = std::time::Instant::now();
        // SAFETY: `out` is live and `cap` is its length.
        let ready = unsafe { axle_reactor_wait(5_000_000_000, out.as_mut_ptr(), 4) };
        let waited = started.elapsed();
        waker.join().expect("the waker thread joins");
        assert_eq!(ready, 0, "a notify names no key");
        assert!(
            waited < Duration::from_secs(2),
            "the wait ran to its timeout instead of ending on the notify: {waited:?}"
        );
        // SAFETY: the handle came from `axle_reactor_notifier` and is released once.
        unsafe { axle_reactor_notifier_release(notifier) };
        axle_reactor_teardown();
    }

    /// A notify that lands before the wait begins is not lost: the next wait
    /// returns at once. A producer notifies between the moment the waiter
    /// decides to park and the moment it blocks.
    #[test]
    fn test_a_notify_before_the_wait_makes_the_next_wait_return() {
        let notifier = axle_reactor_notifier();
        assert!(!notifier.is_null(), "this thread opens a queue");
        // SAFETY: `notifier` is live, from `axle_reactor_notifier`.
        unsafe { axle_reactor_notify(notifier) };
        let mut out = [0i64; 4];
        let started = std::time::Instant::now();
        // SAFETY: `out` is live and `cap` is its length.
        unsafe { axle_reactor_wait(5_000_000_000, out.as_mut_ptr(), 4) };
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the notify sent ahead of the wait was lost"
        );
        // SAFETY: released once, as above.
        unsafe { axle_reactor_notifier_release(notifier) };
        axle_reactor_teardown();
    }

    /// A null handle is refused quietly on every door that takes one.
    #[test]
    fn test_a_null_notifier_is_ignored() {
        // SAFETY: null is the documented "nothing to do" form.
        unsafe {
            axle_reactor_notify(ptr::null());
            axle_reactor_notifier_release(ptr::null());
        }
    }

    /// An untouched thread reports nothing armed, and its teardown is a no-op.
    #[test]
    fn test_an_untouched_thread_has_nothing_armed() {
        axle_reactor_teardown();
        assert_eq!(axle_reactor_has_armed(), 0);
    }
}
