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

use std::cell::{Cell, RefCell};
use std::time::Duration;

use polling::{Event, Events, Poller};

use crate::coro::{PollInterest, RawSocketHandle};

thread_local! {
    /// THIS thread's IO event queue — one poller per event-loop thread. In the
    /// thread-per-core model each loop waits on only its own connections' fds,
    /// so reactors never contend. `Poller::new` can fail (fd exhaustion); a
    /// worker whose reactor cannot start surfaces it as a `JoinHandle::Err →
    /// IllegalStateException` at its `.join()`.
    static POLLER: Poller = Poller::new().expect("async runtime: create IO event poller");
    /// Live registrations on THIS thread's poller. Thread-local `Cell` (no
    /// atomics — a single loop owns it): the park reads it to tell "IO pending"
    /// (wait on the queue) from "nothing to watch" (sleep / offload-wait).
    static ARMED: Cell<usize> = const { Cell::new(0) };
    /// Reusable event buffer for [`wait_ready`] — cleared and refilled each
    /// wait, never scanning more than the OS reports ready.
    static EVENTS: RefCell<Events> = RefCell::new(Events::new());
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

/// Register `id`'s fd for a single readiness notification (oneshot). Called
/// when an IO op first parks. A fd already registered (the one-op-per-fd
/// invariant momentarily broken) is re-armed instead of erroring.
pub(crate) fn arm(id: i64, interest: PollInterest) {
    let ev = event_of(id, interest);
    // SAFETY: the fd is owned by the stdlib `Socket`/`ServerSocket` handle and
    // stays open until its IO future settles — which [`disarm`]s first — so the
    // registration never outlives the fd. `add` borrows it only to register.
    let res = POLLER.with(|p| unsafe { add_raw(p, interest.socket, ev) });
    match res {
        Ok(()) => ARMED.with(|a| a.set(a.get() + 1)),
        // Already registered (invariant momentarily broken, or a stale
        // registration a prior disarm missed): re-point it, no count change.
        Err(_) => rearm(id, interest),
    }
}

/// Re-arm `id`'s fd after a oneshot notification that did not complete the op
/// (`WouldBlock`), so it fires again when the fd is next ready.
pub(crate) fn rearm(id: i64, interest: PollInterest) {
    let ev = event_of(id, interest);
    let _ = POLLER.with(|p| modify_raw(p, interest.socket, ev));
}

/// Drop `socket`'s registration — the op settled (`Done`) or was cancelled.
/// Idempotent: deleting an already-absent fd is ignored.
pub(crate) fn disarm(socket: RawSocketHandle) {
    if POLLER.with(|p| delete_raw(p, socket)).is_ok() {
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
    EVENTS.with(|cell| {
        let mut events = cell.borrow_mut();
        events.clear();
        // `wait` retries `EINTR` internally; a genuine error leaves `out`
        // unchanged, so the driver simply re-parks — no lost wakeup, the
        // registrations persist.
        if POLLER.with(|p| p.wait(&mut events, Some(timeout))).is_ok() {
            out.extend(events.iter().map(|e| e.key as i64));
        }
    });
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
