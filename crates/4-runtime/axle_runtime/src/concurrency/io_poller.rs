//! Persistent IO readiness poller — the async reactor's O(ready) wait.
//!
//! Backs the event loop's "which pending IO is ready?" question with the OS
//! event queue (`polling`: epoll on Linux, kqueue on BSD/macOS, event ports on
//! illumos, IOCP on Windows) instead of re-scanning the whole fd set with
//! `poll(2)` every park. A pending IO future *arms* its fd here — oneshot,
//! keyed by the future's `i64` handle — and [`wait_ready`] blocks until one or
//! more fire, yielding **only** their handles: O(ready), not O(pending). The
//! reactor attempts just those, re-arms a still-blocked one ([`rearm`]) and
//! disarms a settled or cancelled one ([`disarm`]).
//!
//! One poller **per event-loop thread** (`thread_local`): each thread runs an
//! independent loop over its own task table ([`crate::thread::with_tasks`]) and
//! its own reactor, so the N loops of a thread-per-core server never contend —
//! no dispatcher, no lock between loops. `ARMED` (a thread-local count) lets the
//! driver's park tell "IO pending" (wait on the queue) from "nothing to watch"
//! (sleep / offload-wait) without scanning the table.
//!
//! Invariant: at most one pending IO future watches a given fd at a time — the
//! cooperative coroutine model awaits a socket's ops sequentially (a handler
//! does `readAsync` *then* `writeAsync`, never both in flight). An unexpected
//! second arm on a live fd is absorbed by falling back to [`rearm`] rather than
//! erroring, so the invariant's violation degrades to a re-arm, never a panic.

use std::cell::Cell;
use std::time::Duration;

use polling::{Event, Events, Poller};

use crate::coro::{PollInterest, RawSocketHandle};
use crate::lazy_slot::LazySlot;

thread_local! {
    /// THIS thread's IO event queue — one poller per event-loop thread. In the
    /// thread-per-core model each loop waits on only its own connections' fds,
    /// so reactors never contend. `Option`, because `Poller::new` can fail (fd
    /// exhaustion) and a refusal must reach a program as a catchable throw at
    /// the operation that needed it, never as a panic crossing the `extern "C"`
    /// boundary — see [`with_poller`] and [`Armed`].
    ///
    /// In a [`LazySlot`] rather than held directly: a `Poller` owns an OS
    /// descriptor, so it has a destructor, and a thread-local that must be
    /// dropped costs every binary its floor (see [`crate::lazy_slot`]).
    /// [`teardown`] closes it at the end of the thread body, which is the
    /// same moment its destructor would have run.
    static POLLER: LazySlot<Option<Poller>> = const { LazySlot::new() };
    /// Live registrations on THIS thread's poller. Thread-local `Cell` (no
    /// atomics — a single loop owns it): the park reads it to tell "IO pending"
    /// (wait on the queue) from "nothing to watch" (sleep / offload-wait).
    static ARMED: Cell<usize> = const { Cell::new(0) };
    /// Reusable event buffer for [`wait_ready`] — cleared and refilled each
    /// wait, never scanning more than the OS reports ready.
    static EVENTS: LazySlot<Events> = const { LazySlot::new() };
}

/// The `polling` interest for a future's direction, tagged with its handle so
/// [`wait_ready`] can hand the reactor back the exact futures that fired.
fn event_of(id: i64, interest: PollInterest) -> Event {
    let key = id as usize;
    if interest.write {
        Event::writable(key)
    } else {
        Event::readable(key)
    }
}

/// Whether an fd came out of [`arm`] / [`rearm`] actually being watched.
///
/// The answer is a caller's obligation, not a diagnostic. Readiness is the
/// *only* thing that ever attempts a pending IO future again — a round touches
/// what the event queue names and nothing else — so a future whose fd no queue
/// watches is one no round can advance, and the loop would park out its cap
/// for the rest of the program. Every caller therefore settles such a future
/// instead of leaving it pending.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Armed {
    /// The event queue holds a registration; a readiness event will name the
    /// future's handle.
    Watching,
    /// Nothing watches the fd — this thread has no reactor, or the queue
    /// refused the registration.
    Unwatched,
}

/// Register `id`'s fd for a single readiness notification (oneshot). Called
/// when an IO op first parks. A fd already registered (the one-op-per-fd
/// invariant momentarily broken) is re-armed instead of erroring.
pub(crate) fn arm(id: i64, interest: PollInterest) -> Armed {
    let ev = event_of(id, interest);
    // SAFETY: the fd is owned by the stdlib `Socket`/`ServerSocket` handle and
    // stays open until its IO future settles — which [`disarm`]s first — so the
    // registration never outlives the fd. `add` borrows it only to register.
    match with_poller(|p| unsafe { add_raw(p, interest.socket, ev) }) {
        Some(Ok(())) => {
            ARMED.with(|a| a.set(a.get() + 1));
            Armed::Watching
        }
        // Already registered (invariant momentarily broken, or a stale
        // registration a prior disarm missed): re-point it, no count change —
        // whichever arm first registered the fd already counted it. A refusal
        // for any other reason fails the re-point too, and is reported.
        Some(Err(_)) => rearm(id, interest),
        // No reactor on this thread — see [`with_poller`].
        None => Armed::Unwatched,
    }
}

/// Re-arm `id`'s fd after a oneshot notification that did not complete the op
/// (`WouldBlock`), so it fires again when the fd is next ready.
pub(crate) fn rearm(id: i64, interest: PollInterest) -> Armed {
    let ev = event_of(id, interest);
    match with_poller(|p| modify_raw(p, interest.socket, ev)) {
        Some(Ok(())) => Armed::Watching,
        // A re-point nothing accepted leaves the oneshot spent: the fd will
        // not fire again. Saying so is what lets the caller settle the future
        // rather than park on a notification that can no longer come.
        _ => Armed::Unwatched,
    }
}

/// Drop `socket`'s registration — the op settled (`Done`) or was cancelled.
/// Idempotent: deleting an already-absent fd is ignored.
pub(crate) fn disarm(socket: RawSocketHandle) {
    // Only a registration actually dropped decrements the count; no reactor
    // means there was none to drop.
    if matches!(with_poller(|p| delete_raw(p, socket)), Some(Ok(()))) {
        ARMED.with(|a| a.set(a.get().saturating_sub(1)));
    }
}

/// `true` when at least one IO future is registered on THIS thread's poller —
/// the driver waits on the queue only then; otherwise it sleeps (timers) or
/// blocks on an offload.
pub(crate) fn has_armed() -> bool {
    ARMED.with(|a| a.get()) != 0
}

/// Block up to `timeout` for registered IO to become ready, appending each
/// ready future's handle to `out`. Only the fds the OS reports ready are
/// touched — the whole point of the epoll/kqueue backing over `poll(2)`.
pub(crate) fn wait_ready(timeout: Duration, out: &mut Vec<i64>) {
    EVENTS.with(|slot| {
        slot.with(Events::new, |events| {
            events.clear();
            // `wait` retries `EINTR` internally. A refused wait — or no
            // reactor at all — leaves `out` unchanged, so the driver simply
            // re-parks: no lost wakeup, the registrations persist.
            if matches!(with_poller(|p| p.wait(events, Some(timeout))), Some(Ok(_))) {
                out.extend(events.iter().map(|e| e.key as i64));
            }
        });
    });
}

/// Run `f` against this thread's event queue, opening it on first use.
///
/// `None` means there is no reactor to run `f` against, from either of two
/// causes the callers answer identically:
///
/// - the operating system refused to create the event queue (descriptor
///   exhaustion). Refused once is refused for the thread: the slot keeps the
///   empty answer rather than paying a failing syscall on every arm.
/// - the thread-local storage did not answer. [`POLLER`] is `const`-built and
///   carries no destructor, so this does not arise — but it is *reported*
///   rather than asserted, because the assertion would be `LocalKey::with`'s
///   own. That is a `std` entry point, and whenever `R` carries a niche the
///   optimiser cannot discharge — an `io::Result`, as every caller here hands
///   back — the unreachable arm survives as a call the linker follows into
///   `std` in every program (`.claude/roadmap/perf.md` §6.9).
///
/// A refusal is not a panic for the same reason: `expect` here would abort a
/// program across its `extern "C"` boundary where [`Armed`] lets the operation
/// that needed the reactor raise a throw the program can catch.
fn with_poller<R>(f: impl FnOnce(&Poller) -> R) -> Option<R> {
    POLLER
        .try_with(|slot| slot.with(|| Poller::new().ok(), |p| p.as_ref().map(f)))
        .ok()
        .flatten()
}

/// Close this thread's event queue and release its event buffer. Called
/// by [`crate::thread_teardown::run`]; a thread that never armed an fd
/// has neither.
pub(crate) fn teardown() {
    EVENTS.with(|s| s.clear());
    POLLER.with(|s| s.clear());
    // The registrations died with the queue, so the count dies with them:
    // left standing, `has_armed` would report fds nothing watches and a
    // thread that keeps working after its teardown would wait out the full
    // park timeout on an empty queue every round.
    ARMED.with(|a| a.set(0));
}

/// Forget one registration the queue has already dropped on its own — a
/// re-point it refused (`Armed::Unwatched`). `disarm` cannot count it: the
/// delete it would key the decrement on fails too, for the same reason.
pub(crate) fn forget_dropped(socket: RawSocketHandle) {
    // The delete is attempted for the platform that still holds the fd, and
    // its verdict is not the count's: the registration this future added is
    // gone either way.
    let _ = with_poller(|p| delete_raw(p, socket));
    ARMED.with(|a| a.set(a.get().saturating_sub(1)));
}

// ── Platform seam: raw handle → `polling` source ────────────────────────────
// The reactor logic above is OS-agnostic; only the raw-handle borrow differs
// (a Unix `RawFd`, a Windows `RawSocket`). `polling` itself abstracts the event
// queue, so this is the single per-OS line, not a per-OS reactor.

#[cfg(unix)]
unsafe fn add_raw(poller: &Poller, sock: RawSocketHandle, ev: Event) -> std::io::Result<()> {
    poller.add(sock as std::os::fd::RawFd, ev)
}
#[cfg(unix)]
fn modify_raw(poller: &Poller, sock: RawSocketHandle, ev: Event) -> std::io::Result<()> {
    // SAFETY: `sock` is a live fd owned by its stdlib handle (see `arm`).
    poller.modify(
        unsafe { std::os::fd::BorrowedFd::borrow_raw(sock as std::os::fd::RawFd) },
        ev,
    )
}
#[cfg(unix)]
fn delete_raw(poller: &Poller, sock: RawSocketHandle) -> std::io::Result<()> {
    // SAFETY: as `modify_raw`.
    poller.delete(unsafe { std::os::fd::BorrowedFd::borrow_raw(sock as std::os::fd::RawFd) })
}

#[cfg(windows)]
unsafe fn add_raw(poller: &Poller, sock: RawSocketHandle, ev: Event) -> std::io::Result<()> {
    poller.add(sock as std::os::windows::io::RawSocket, ev)
}
#[cfg(windows)]
fn modify_raw(poller: &Poller, sock: RawSocketHandle, ev: Event) -> std::io::Result<()> {
    // SAFETY: `sock` is a live SOCKET owned by its stdlib handle (see `arm`).
    poller.modify(
        unsafe {
            std::os::windows::io::BorrowedSocket::borrow_raw(
                sock as std::os::windows::io::RawSocket,
            )
        },
        ev,
    )
}
#[cfg(windows)]
fn delete_raw(poller: &Poller, sock: RawSocketHandle) -> std::io::Result<()> {
    // SAFETY: as `modify_raw`.
    poller.delete(unsafe {
        std::os::windows::io::BorrowedSocket::borrow_raw(sock as std::os::windows::io::RawSocket)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A socket handle no event queue will accept. It stands in for the
    /// reasons a *live* fd is refused — the queue does not take this kind of
    /// handle, the descriptor is already gone — which are the ones a test
    /// cannot arrange on demand.
    ///
    /// Far from any handle this process owns, and deliberately **not** the
    /// all-ones sentinel: that value is `INVALID_SOCKET`, which the reactor
    /// crate asserts against rather than reporting, so it would test the
    /// dependency's precondition instead of this module's answer.
    /// Spelled from the handle type's own maximum so it has a value on both
    /// handle widths: the largest non-negative fd on unix, which no
    /// descriptor table holds (a negative one would trip the reactor's own
    /// precondition, not the queue's refusal), and all bits but the low four
    /// on Windows.
    const UNACCEPTABLE: RawSocketHandle = RawSocketHandle::MAX - 0xF;

    /// A refused registration must say so, not report success. It is the only
    /// thing standing between an IO future and a park that never ends:
    /// readiness is what attempts a pending future again, so an fd nothing
    /// watches is a future no round can advance, and a caller told
    /// `Watching` would file it and wait forever.
    #[test]
    fn test_arm_reports_unwatched_when_the_queue_refuses_the_fd() {
        let interest = PollInterest {
            socket: UNACCEPTABLE,
            write: false,
        };
        assert_eq!(arm(1, interest), Armed::Unwatched);
        assert_eq!(rearm(1, interest), Armed::Unwatched);
        assert!(
            !has_armed(),
            "a registration the queue refused must not be counted as armed"
        );
        teardown();
    }

    /// Forgetting a registration the queue has already dropped is what
    /// `disarm` cannot do: its decrement is keyed on a delete that fails for
    /// the same reason the re-point did. The count must come back down, or
    /// `has_armed` reports an fd nothing watches and the loop waits out its
    /// full park every round instead of blocking on an offload.
    #[test]
    fn test_forget_dropped_never_leaves_a_phantom_registration() {
        let interest = PollInterest {
            socket: UNACCEPTABLE,
            write: false,
        };
        assert_eq!(arm(2, interest), Armed::Unwatched);
        forget_dropped(interest.socket);
        assert!(!has_armed());

        // And it floors at zero: a second call on a socket already forgotten
        // is a no-op, not a wrap into a count nothing can bring down.
        forget_dropped(interest.socket);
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
}
