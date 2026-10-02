//! The event loop's view of the IO readiness reactor.
//!
//! # Pipeline role
//!
//! A pending IO future *arms* its handle here — oneshot, keyed by the future's
//! `i64` — and [`wait_ready`] blocks until one or more fire, yielding **only**
//! their handles: O(ready), not O(pending). The reactor attempts just those,
//! re-arms a still-blocked one ([`rearm`]) and disarms a settled or cancelled
//! one ([`disarm`]).
//!
//! One queue **per event-loop thread**: each thread runs an independent loop
//! over its own task table ([`crate::thread::with_tasks`]) and its own queue,
//! so the N loops of a thread-per-core server never contend — no dispatcher,
//! no lock between loops.
//!
//! # Where the queue actually lives, and why it is not here
//!
//! In [`axle_reactor`](https://docs.rs/axle_reactor), reached by C symbol and
//! never as a Rust item. The queue itself is `polling` — epoll, kqueue, event
//! ports, IOCP — and `polling` reaches `std`. A crate this one *depends on*
//! puts `std` in the object every compiled program links, and with it the
//! panic hook, the DWARF backtrace reader and the symbol demangler that a
//! stripped binary can never use. Named across a C boundary instead, it is
//! invisible to this crate's dependency graph.
//!
//! The same boundary is what makes the queue replaceable: a hand-written
//! epoll/IOCP would change that crate and not a line of this file.
//!
//! # Entry / exit invariants
//!
//! Entry: at most one pending IO future watches a given handle at a time — the
//! cooperative model awaits a socket's operations in sequence, so a handler
//! does `readAsync` *then* `writeAsync`, never both in flight. A second arm on
//! a live handle is absorbed as a re-point rather than an error.
//!
//! Exit: every answer is total, and [`Armed`] is the one a caller must act on.

use core::time::Duration;

use crate::coro::{PollInterest, RawSocketHandle};

/// How many ready handles one [`wait_ready`] collects.
///
/// A batch size, not a bound on what may be pending: the reactor reports at
/// most this many per wait and leaves the rest armed, so the next round takes
/// them. Sized to hold a busy server's ready set in one round while the buffer
/// stays a stack frame's — a larger one would cost every park, and a smaller
/// one would cost a round trip on exactly the loops that are busiest.
const IO_READY_BATCH: usize = 256;

// The reactor's C surface. Declared rather than imported: `axle_reactor` is a
// separate archive precisely so this crate names none of what it depends on —
// see the module header.
extern "C" {
    /// Register a handle for one readiness notification, tagged `key`.
    /// Answers non-zero when the queue holds a registration, `0` when nothing
    /// watches the handle.
    fn axle_reactor_arm(key: i64, socket: i64, writable: i32) -> i32;
    /// Re-point an existing registration. Same answers as `axle_reactor_arm`.
    fn axle_reactor_rearm(key: i64, socket: i64, writable: i32) -> i32;
    /// Drop a registration. Idempotent.
    fn axle_reactor_disarm(socket: i64);
    /// Forget a registration the queue already dropped on its own.
    fn axle_reactor_forget_dropped(socket: i64);
    /// Non-zero while this thread's queue holds at least one registration.
    fn axle_reactor_has_armed() -> i32;
    /// Block for readiness, writing up to `cap` ready keys into `out` and
    /// answering how many were written.
    fn axle_reactor_wait(timeout_nanos: u64, out: *mut i64, cap: i64) -> i64;
    /// Close this thread's queue and release its event buffer.
    fn axle_reactor_teardown();
}

/// Whether a handle came out of [`arm`] / [`rearm`] actually being watched.
///
/// The answer is a caller's obligation, not a diagnostic. Readiness is the
/// *only* thing that ever attempts a pending IO future again — a round touches
/// what the event queue names and nothing else — so a future whose handle no
/// queue watches is one no round can advance, and the loop would park out its
/// cap for the rest of the program. Every caller therefore settles such a
/// future instead of leaving it pending.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Armed {
    /// The event queue holds a registration; a readiness event will name the
    /// future's handle.
    Watching,
    /// Nothing watches the handle — this thread has no reactor, or the queue
    /// refused the registration.
    Unwatched,
}

/// A socket handle as the reactor takes it.
///
/// One spelling for two widths, and a reinterpretation rather than a value
/// conversion: on unix the handle is a `RawFd` (`i32`, negative for the
/// invalid one) and this sign-extends; on Windows it is a `SOCKET` (`u64`
/// holding a kernel handle) and this reinterprets the bits. The reactor casts
/// straight back to the platform's own type, so the pair round-trips exactly
/// — which is the property that matters, since nothing on either side reads
/// the value as a number.
fn handle_bits(socket: RawSocketHandle) -> i64 {
    socket as i64
}

/// The reactor's answer, read back into this crate's vocabulary. Every
/// non-zero code is [`Armed::Watching`]: the one fact shared across the C
/// boundary is the sentinel `0` — nothing watches the handle — and the
/// reactor's exhaustive `code_of` is what forces a third answer to be given a
/// code there, so a new one cannot quietly read as watching.
fn armed_of(code: i32) -> Armed {
    if code != 0 {
        Armed::Watching
    } else {
        Armed::Unwatched
    }
}

/// Register `id`'s handle for a single readiness notification (oneshot).
/// Called when an IO op first parks.
pub(crate) fn arm(id: i64, interest: PollInterest) -> Armed {
    // SAFETY: the handle is owned by the stdlib `Socket` / `ServerSocket` and
    // stays open until its IO future settles — which disarms first — so the
    // registration never outlives it. The reactor only borrows it to register.
    armed_of(unsafe {
        axle_reactor_arm(id, handle_bits(interest.socket), i32::from(interest.write))
    })
}

/// Re-arm `id`'s handle after a oneshot notification that did not complete the
/// op (`WouldBlock`), so it fires again when the handle is next ready.
pub(crate) fn rearm(id: i64, interest: PollInterest) -> Armed {
    // SAFETY: as [`arm`].
    armed_of(unsafe {
        axle_reactor_rearm(id, handle_bits(interest.socket), i32::from(interest.write))
    })
}

/// Drop `socket`'s registration — the op settled (`Done`) or was cancelled.
/// Idempotent.
pub(crate) fn disarm(socket: RawSocketHandle) {
    // SAFETY: a plain scalar across the boundary; the reactor dereferences
    // nothing.
    unsafe { axle_reactor_disarm(handle_bits(socket)) }
}

/// Forget one registration the queue has already dropped on its own — a
/// re-point it refused ([`Armed::Unwatched`]). [`disarm`] cannot count it: the
/// delete it would key the decrement on fails too, for the same reason.
pub(crate) fn forget_dropped(socket: RawSocketHandle) {
    // SAFETY: as [`disarm`].
    unsafe { axle_reactor_forget_dropped(handle_bits(socket)) }
}

/// `true` when at least one IO future is registered on THIS thread's queue —
/// the driver waits on it only then; otherwise it sleeps (timers) or blocks on
/// an offload.
pub(crate) fn has_armed() -> bool {
    // SAFETY: no arguments, a scalar answer.
    unsafe { axle_reactor_has_armed() != 0 }
}

/// Block up to `timeout` for registered IO to become ready, appending each
/// ready future's handle to `out`.
///
/// Only the handles the OS reports ready are touched — the whole point of the
/// event queue over a `poll(2)` scan of everything pending.
pub(crate) fn wait_ready(timeout: Duration, out: &mut Vec<i64>) {
    let mut batch = [0i64; IO_READY_BATCH];
    // SAFETY: `batch` is live for the call and exactly `IO_READY_BATCH` `i64`s
    // long, which is the capacity handed over; the reactor writes no more.
    let ready = unsafe {
        axle_reactor_wait(
            saturating_nanos(timeout),
            batch.as_mut_ptr(),
            IO_READY_BATCH as i64,
        )
    };
    let Ok(ready) = usize::try_from(ready) else {
        // A negative count is not an answer this side can act on. Leaving
        // `out` untouched makes the driver re-park, which is what a refused
        // wait already does: no lost wakeup, the registrations persist.
        return;
    };
    if let Some(keys) = batch.get(..ready.min(IO_READY_BATCH)) {
        out.extend_from_slice(keys);
    }
}

/// `timeout` in whole nanoseconds, clamped rather than wrapped.
///
/// A park deadline is bounded by the scheduler's own cap, so the clamp is
/// unreachable — and it is a clamp rather than an `as` cast because the wrap
/// would run the wrong way: a duration too large to express would become a
/// short timeout, turning one long park into a spin.
fn saturating_nanos(timeout: Duration) -> u64 {
    u64::try_from(timeout.as_nanos()).unwrap_or(u64::MAX)
}

/// Close this thread's event queue and release its event buffer. Called by
/// [`crate::thread_teardown::run`]; a thread that never armed a handle has
/// neither.
pub(crate) fn teardown() {
    // SAFETY: no arguments, no answer.
    unsafe { axle_reactor_teardown() }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{arm, forget_dropped, has_armed, rearm, teardown, wait_ready, Armed};
    use crate::coro::{PollInterest, RawSocketHandle};

    /// A handle no event queue will accept. It stands in for the reasons a
    /// *live* handle is refused — the queue does not take this kind, the
    /// descriptor is already gone — which are the ones a test cannot arrange
    /// on demand.
    ///
    /// Deliberately not the all-ones sentinel: that value is `INVALID_SOCKET`,
    /// which the queue asserts against rather than reporting, so it would test
    /// the dependency's precondition instead of this seam's answer.
    const UNACCEPTABLE: RawSocketHandle = (i32::MAX - 0xF) as RawSocketHandle;

    fn refused() -> PollInterest {
        PollInterest {
            socket: UNACCEPTABLE,
            write: false,
        }
    }

    /// A refused registration must say so, not report success. It is the only
    /// thing standing between an IO future and a park that never ends.
    #[test]
    fn test_arm_reports_unwatched_when_the_queue_refuses_the_handle() {
        assert_eq!(arm(1, refused()), Armed::Unwatched);
        assert_eq!(rearm(1, refused()), Armed::Unwatched);
        assert!(
            !has_armed(),
            "a registration the queue refused must not be counted as armed"
        );
        teardown();
    }

    /// The count comes back down, or `has_armed` reports a handle nothing
    /// watches and the loop waits out its full park every round.
    #[test]
    fn test_forget_dropped_never_leaves_a_phantom_registration() {
        assert_eq!(arm(2, refused()), Armed::Unwatched);
        forget_dropped(UNACCEPTABLE);
        assert!(!has_armed());
        teardown();
    }

    /// A wait on an empty queue is a timeout, not an error: it names no
    /// handles and the driver re-parks.
    #[test]
    fn test_wait_ready_on_an_empty_queue_appends_nothing() {
        let mut out = vec![7i64];
        wait_ready(Duration::from_millis(1), &mut out);
        assert_eq!(out, vec![7i64], "an empty queue named a ready handle");
        teardown();
    }
}
