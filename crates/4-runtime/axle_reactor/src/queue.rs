//! One event queue per event-loop thread, and what arms and drains it.
//!
//! # Pipeline role
//!
//! The reactor proper. A pending IO future *arms* its handle here — oneshot,
//! keyed by the future's `i64` — and [`wait`] blocks until one or more fire,
//! yielding **only** their keys: O(ready), not O(pending). The caller attempts
//! just those, re-arms a still-blocked one and disarms a settled one.
//!
//! One queue **per thread**: each event loop runs over its own task table and
//! its own queue, so the N loops of a thread-per-core server never contend —
//! no dispatcher, no lock between loops.
//!
//! # Entry / exit invariants
//!
//! Entry: at most one pending future watches a given handle at a time. The
//! cooperative model awaits a socket's operations in sequence, so a second arm
//! on a live handle is the invariant momentarily broken rather than a race —
//! and it degrades to a re-point ([`arm`] falls back to [`rearm`]) instead of
//! an error, because a reactor that refused would strand the future.
//!
//! Exit: every answer is total. The operating system can refuse to create a
//! queue (descriptor exhaustion) and can refuse a registration; both are
//! reported as [`Watch::Unwatched`] and never as a panic, because the caller
//! is across a C boundary where a panic is undefined behaviour and where
//! saying "nothing watches this" lets the operation raise something a program
//! can catch.

use core::cell::Cell;
use core::num::NonZeroUsize;
use std::time::Duration;

use polling::{Event, Events, Poller};

use crate::slot::Slot;
use crate::{platform, RawSocket};

thread_local! {
    /// THIS thread's event queue. `Option`, because `Poller::new` can fail and
    /// a refusal must reach the program as a catchable throw at the operation
    /// that needed it, never as a panic crossing the C boundary.
    static POLLER: Slot<Option<Poller>> = const { Slot::new() };
    /// Reusable event buffer, cleared and refilled each wait so nothing ever
    /// scans more than the OS reported ready.
    static EVENTS: Slot<Events> = const { Slot::new() };
    /// Live registrations on THIS thread's queue. A plain `Cell` — one loop
    /// owns it, so there is nothing to synchronise. The driver reads it to
    /// tell "IO pending" (wait on the queue) from "nothing to watch" (sleep,
    /// or block on an offload) without walking the task table.
    static ARMED: Cell<usize> = const { Cell::new(0) };
}

// ─── Every access below is `try_with`, and that is the whole point ──────
//
// `LocalKey::with` is `try_with().expect(…)`, and the panicking arm it adds
// is a `std` entry point. Unreachable here — all three slots are
// `const`-built and carry no drop glue, so TLS cannot be past its teardown
// — but unreachable is not absent: the call survives in this object, the
// linker follows it, and `std`'s unit comes with it. An archive's object is
// taken all or nothing, so that one edge puts the panic hook, the DWARF
// backtrace reader and the symbol demangler into every binary this compiler
// produces, `fn main() { return 0; }` included.
//
// Each site therefore states what it answers when TLS does not, and every
// one of them says the same thing in its own terms: **this thread has no
// queue.** Nothing is armed, no event is written, and there is nothing to
// release — which is exactly true of a thread whose storage is gone.

/// Whether a handle came out of [`arm`] / [`rearm`] actually being watched.
///
/// The answer is the caller's obligation, not a diagnostic. Readiness is the
/// *only* thing that ever attempts a pending IO future again — a round touches
/// what the queue names and nothing else — so a future no queue watches is one
/// no round can advance, and the loop would park out its cap for the rest of
/// the program. Every caller therefore settles such a future instead of
/// leaving it pending.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Watch {
    /// The queue holds a registration; a readiness event will name the key.
    Watching,
    /// Nothing watches the handle — this thread has no queue, or the queue
    /// refused the registration.
    Unwatched,
}

/// The `polling` interest for one direction, tagged with the key [`wait`]
/// hands back so the caller knows which futures fired.
fn event_of(key: i64, writable: bool) -> Event {
    let key = key as usize;
    if writable {
        Event::writable(key)
    } else {
        Event::readable(key)
    }
}

/// Register `socket` for a single readiness notification, tagged `key`.
///
/// A handle already registered is re-pointed rather than refused: see the
/// module header on why the one-op-per-handle invariant degrades instead of
/// erroring.
pub(crate) fn arm(key: i64, socket: RawSocket, writable: bool) -> Watch {
    let ev = event_of(key, writable);
    // SAFETY: the caller owns `socket` and disarms before closing it — the
    // module header states the obligation, and the runtime's IO futures hold
    // it.
    match with_poller(|p| unsafe { platform::add(p, socket, ev) }) {
        Some(Ok(())) => {
            let _ = ARMED.try_with(|a| a.set(a.get() + 1));
            Watch::Watching
        }
        // Already registered, or refused for another reason. Re-pointing
        // answers both: the count does not change, because whichever arm
        // first registered this handle already counted it, and a refusal that
        // is not "already there" fails the re-point too and is reported.
        Some(Err(_)) => rearm(key, socket, writable),
        // No queue on this thread — see [`with_poller`].
        None => Watch::Unwatched,
    }
}

/// Re-point `socket`'s registration after a oneshot fired without completing
/// the operation, so it fires again when the handle is next ready.
pub(crate) fn rearm(key: i64, socket: RawSocket, writable: bool) -> Watch {
    let ev = event_of(key, writable);
    match with_poller(|p| platform::modify(p, socket, ev)) {
        Some(Ok(())) => Watch::Watching,
        // A re-point nothing accepted leaves the oneshot spent: this handle
        // will not fire again. Saying so is what lets the caller settle the
        // future instead of parking on a notification that cannot come.
        _ => Watch::Unwatched,
    }
}

/// Drop `socket`'s registration — the operation settled or was cancelled.
/// Idempotent: deleting an absent registration is ignored.
pub(crate) fn disarm(socket: RawSocket) {
    // Only a registration actually dropped decrements the count; no queue
    // means there was none to drop.
    if matches!(with_poller(|p| platform::delete(p, socket)), Some(Ok(()))) {
        let _ = ARMED.try_with(|a| a.set(a.get().saturating_sub(1)));
    }
}

/// Forget one registration the queue has already dropped on its own — a
/// re-point it refused.
///
/// [`disarm`] cannot count this case: the delete it keys its decrement on
/// fails too, and for the same reason. The delete is still attempted, for the
/// platform that does still hold the handle, but its verdict is not the
/// count's — the registration this future added is gone either way.
pub(crate) fn forget_dropped(socket: RawSocket) {
    let _ = with_poller(|p| platform::delete(p, socket));
    let _ = ARMED.try_with(|a| a.set(a.get().saturating_sub(1)));
}

/// Whether at least one registration is live on THIS thread's queue.
pub(crate) fn has_armed() -> bool {
    ARMED.try_with(|a| a.get()).unwrap_or(0) != 0
}

/// Block up to `timeout` for registered IO to become ready, writing each ready
/// key into `out` and answering how many were written.
///
/// Never writes more than `out.len()`: the event buffer is built with exactly
/// that capacity, so the queue cannot report more readiness than the caller
/// can take. That matters more than it looks — the registrations are oneshot,
/// so a notification dropped for want of room is one that never comes again.
pub(crate) fn wait(timeout: Duration, out: &mut [i64]) -> usize {
    // Read before the buffer is borrowed mutably below, and once: the event
    // buffer is built to this size on first use, and a later wait with a
    // smaller `out` is bounded by the copy loop rather than by a rebuild.
    let Some(capacity) = NonZeroUsize::new(out.len()) else {
        return 0;
    };
    EVENTS
        .try_with(|slot| {
            slot.with(
                || Events::with_capacity(capacity),
                |events| {
                    events.clear();
                    // `wait` retries `EINTR` internally. A refused wait — or no
                    // queue at all — writes nothing, so the caller simply re-parks:
                    // no lost wakeup, the registrations persist.
                    if !matches!(with_poller(|p| p.wait(events, Some(timeout))), Some(Ok(_))) {
                        return 0;
                    }
                    let mut written = 0;
                    for ev in events.iter() {
                        let Some(cell) = out.get_mut(written) else {
                            break;
                        };
                        *cell = ev.key as i64;
                        written += 1;
                    }
                    written
                },
            )
        })
        .unwrap_or(0)
}

/// Close this thread's queue and release its event buffer.
///
/// The registrations died with the queue, so the count dies with them: left
/// standing, [`has_armed`] would report handles nothing watches, and a thread
/// that keeps working after its teardown would wait out the full park timeout
/// on an empty queue every round.
pub(crate) fn teardown() {
    let _ = EVENTS.try_with(Slot::clear);
    let _ = POLLER.try_with(Slot::clear);
    let _ = ARMED.try_with(|a| a.set(0));
}

/// Run `f` against this thread's queue, opening it on first use.
///
/// `None` means there is no queue to run `f` against, from either of two
/// causes the callers answer identically:
///
/// - the operating system refused to create it (descriptor exhaustion).
///   Refused once is refused for the thread: the slot keeps the empty answer
///   rather than paying a failing syscall on every arm.
/// - thread-local storage did not answer. [`POLLER`] is `const`-built and
///   carries no drop glue, so this does not arise — but it is *reported*
///   rather than asserted, because the assertion would be `LocalKey::with`'s
///   own, and that is a `std` entry point whose unreachable arm survives as a
///   call the linker follows.
///
/// A refusal is not a panic for the same reason: an `expect` here would abort
/// a program across its C boundary, where [`Watch`] lets the operation that
/// needed the queue raise a throw the program can catch.
fn with_poller<R>(f: impl FnOnce(&Poller) -> R) -> Option<R> {
    POLLER
        .try_with(|slot| slot.with(|| Poller::new().ok(), |p| p.as_ref().map(f)))
        .ok()
        .flatten()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{arm, disarm, forget_dropped, has_armed, rearm, teardown, wait, Watch, ARMED};
    use crate::RawSocket;

    /// A handle no event queue will accept. It stands in for the reasons a
    /// *live* handle is refused — the queue does not take this kind, the
    /// descriptor is already gone — which are the ones a test cannot arrange
    /// on demand.
    ///
    /// Far from any handle this process owns, and deliberately **not** the
    /// all-ones sentinel: that value is `INVALID_SOCKET`, which `polling`
    /// asserts against rather than reporting, so it would test the
    /// dependency's precondition instead of this module's answer. Spelled from
    /// the *narrow* handle's maximum so it survives the cast on both widths:
    /// the largest non-negative fd on unix, which no descriptor table holds —
    /// a negative one would trip the same precondition — and a large socket
    /// value on Windows.
    const UNACCEPTABLE: RawSocket = (i32::MAX - 0xF) as RawSocket;

    /// A refused registration must say so, not report success. It is the only
    /// thing standing between an IO future and a park that never ends:
    /// readiness is what attempts a pending future again, so a handle nothing
    /// watches is a future no round can advance, and a caller told
    /// `Watching` would file it and wait forever.
    #[test]
    fn test_arm_reports_unwatched_when_the_queue_refuses_the_handle() {
        assert_eq!(arm(1, UNACCEPTABLE, false), Watch::Unwatched);
        assert_eq!(rearm(1, UNACCEPTABLE, false), Watch::Unwatched);
        assert!(
            !has_armed(),
            "a registration the queue refused must not be counted as armed"
        );
        teardown();
    }

    /// Forgetting a registration the queue has already dropped is what
    /// `disarm` cannot do: its decrement is keyed on a delete that fails for
    /// the same reason the re-point did. The count must come back down, or
    /// `has_armed` reports a handle nothing watches and the loop waits out its
    /// full park every round instead of blocking on an offload.
    #[test]
    fn test_forget_dropped_never_leaves_a_phantom_registration() {
        assert_eq!(arm(2, UNACCEPTABLE, false), Watch::Unwatched);
        forget_dropped(UNACCEPTABLE);
        assert!(!has_armed());

        // And it floors at zero: a second call on a handle already forgotten
        // is a no-op, not a wrap into a count nothing can bring down.
        forget_dropped(UNACCEPTABLE);
        assert!(!has_armed());
        teardown();
    }

    /// Disarming something never armed is not a fault — the settle and cancel
    /// paths both reach it, and only one of them armed.
    #[test]
    fn test_disarm_of_an_unarmed_handle_is_a_noop() {
        disarm(UNACCEPTABLE);
        assert!(!has_armed());
        teardown();
    }

    /// A thread that keeps working after its teardown gets a fresh queue, so
    /// the count has to be fresh with it — a survivor would make every later
    /// round wait on registrations the new queue does not hold.
    #[test]
    fn test_teardown_clears_the_armed_count_with_the_queue() {
        ARMED.with(|a| a.set(3));
        teardown();
        assert!(
            !has_armed(),
            "the count dies with the registrations it counted"
        );
    }

    /// A wait with nowhere to put the answer asks the operating system for
    /// nothing. The registrations are oneshot, so a notification with no room
    /// is one that never comes again — not asking is the only honest way to
    /// have none.
    #[test]
    fn test_wait_into_an_empty_buffer_asks_for_nothing() {
        assert_eq!(wait(Duration::from_millis(0), &mut []), 0);
        teardown();
    }

    /// A wait on an empty queue is a timeout, not an error, and it names no
    /// keys — the driver simply re-parks.
    #[test]
    fn test_wait_on_an_empty_queue_reports_no_ready_keys() {
        let mut out = [0i64; 4];
        assert_eq!(wait(Duration::from_millis(1), &mut out), 0);
        teardown();
    }
}
