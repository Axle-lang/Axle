//! The event loop's view of the IO readiness reactor.
//!
//! # Pipeline role
//!
//! A pending IO future *arms* its handle here — oneshot, keyed by the future's
//! `i64` — and [`wait_ready`] blocks until one or more fire, yielding **only**
//! their handles: O(ready), not O(pending). The reactor attempts just those,
//! re-arms a still-blocked one ([`rearm`]) and releases one that settled or was
//! cancelled ([`disarm_key`]) — its own key, leaving any sibling's
//! registration alone.
//!
//! The stdlib socket seam reaches the descriptor-level releases through the two
//! C entries here and never through the reactor's own surface:
//! [`axle_io_release_socket`] drops this thread's registration before a
//! descriptor closes, and [`axle_io_abandon_socket`] carries a `close()` made
//! on any thread to every carrier that armed the socket ([`abandon`]), whose
//! next wait hands the keys back to its round to be settled there.
//!
//! One queue **per event-loop thread**: each thread runs an independent loop
//! over its own task table ([`crate::thread::with_tasks`]) and its own queue,
//! so the N loops of a carrier-per-core server never contend — no dispatcher,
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
//! Entry: any number of pending IO futures may watch one handle. The reactor
//! registers one descriptor and holds the set of keys armed on it, so a second
//! arm on a live handle is a second waiter, and a handle the operating system
//! reports ready wakes every one of them.
//!
//! Exit: a settled or cancelled op leaves the set on its own key, and the
//! descriptor stays registered while a sibling of its is armed — the other
//! side of the same rule, since a waiter whose release took the registration
//! with it would never be woken again. Every answer is total, and [`Armed`] is
//! the one a caller must act on.

use core::ffi::c_void;
use core::ptr::{self, NonNull};
use core::time::Duration;

use crate::coro::{PollInterest, RawSocketHandle};

#[path = "io_abandon.rs"]
mod abandon;

use abandon::ArmedKey;

/// How many ready handles one [`wait_ready`] collects.
///
/// A batch size, not a bound on what may be pending: the rest stay armed for
/// the next round. Large enough for a busy server's ready set, small enough
/// that the buffer stays on the stack.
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
    /// Drop one key's registration on a descriptor, leaving any sibling's.
    fn axle_reactor_disarm_key(key: i64, socket: i64);
    /// Forget a registration the queue already dropped on its own and hand back
    /// every key the descriptor still held — or, with a null `out`, count them.
    fn axle_reactor_forget_dropped(socket: i64, out: *mut i64, cap: i64) -> i64;
    /// Whether this thread's queue holds a registration for `key`.
    fn axle_reactor_is_armed(key: i64) -> i32;
    /// Non-zero while this thread's queue holds at least one registration.
    fn axle_reactor_has_armed() -> i32;
    /// Block for readiness, writing up to `cap` ready keys into `out` and
    /// answering how many were written.
    fn axle_reactor_wait(timeout_nanos: u64, out: *mut i64, cap: i64) -> i64;
    /// Close this thread's queue and release its event buffer.
    fn axle_reactor_teardown();
    /// A handle another thread wakes this thread's wait with; null when this
    /// thread has no queue. One reference, given back by
    /// `axle_reactor_notifier_release`.
    fn axle_reactor_notifier() -> *const c_void;
    /// Wake the wait the handle names — the current one, or the next.
    fn axle_reactor_notify(notifier: *const c_void);
    /// Give back a handle `axle_reactor_notifier` answered.
    fn axle_reactor_notifier_release(notifier: *const c_void);
}

/// A way to end another thread's [`wait_ready`] from outside it: the wait
/// blocks on the kernel's event queue, where a condvar's notify cannot reach.
///
/// Holds one reference to the queue, so a notify after that thread's teardown
/// lands on an open descriptor.
pub(crate) struct ReactorNotifier(NonNull<c_void>);

// SAFETY: the handle is a counted reference to a `polling::Poller`, which is
// `Sync`, and its notify is documented as callable from any thread; the
// reference is released exactly once, by whichever thread drops this.
unsafe impl Send for ReactorNotifier {}
// SAFETY: as `Send` — every use is a notify, which the queue serialises itself.
unsafe impl Sync for ReactorNotifier {}

impl ReactorNotifier {
    /// This thread's notifier; `None` when the thread has no queue.
    pub(crate) fn current() -> Option<Self> {
        // SAFETY: no arguments; the answer is null or a reference this value
        // now owns.
        NonNull::new(unsafe { axle_reactor_notifier() }.cast_mut()).map(Self)
    }

    /// End the wait this notifier names, or the next one if none is running.
    pub(crate) fn notify(&self) {
        // SAFETY: `self.0` is a live reference, held until `drop`.
        unsafe { axle_reactor_notify(self.0.as_ptr()) }
    }
}

impl Drop for ReactorNotifier {
    fn drop(&mut self) {
        // SAFETY: the reference `current` took, released once here.
        unsafe { axle_reactor_notifier_release(self.0.as_ptr()) }
    }
}

/// Whether a handle came out of [`arm`] / [`rearm`] actually being watched.
///
/// The answer is a caller's obligation: readiness is the only thing that ever
/// attempts a pending IO future again, so an unwatched one must be settled, not
/// left pending.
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
/// A reinterpretation, not a value conversion — sign-extending a unix `RawFd`,
/// reinterpreting a Windows `SOCKET`'s bits. The reactor casts straight back,
/// so the pair round-trips exactly.
fn handle_bits(socket: RawSocketHandle) -> i64 {
    socket as i64
}

/// The reactor's answer, read back into this crate's vocabulary. Only the
/// sentinel `0` is shared across the C boundary; the reactor's exhaustive
/// `code_of` keeps a new answer from quietly reading as watching.
fn armed_of(code: i32) -> Armed {
    if code != 0 {
        Armed::Watching
    } else {
        Armed::Unwatched
    }
}

/// Register `id`'s handle for a single readiness notification (oneshot).
/// Called when an IO op first parks. A handle another op already waits on
/// takes `id` into the set of waiters armed on it, so both are woken when it
/// is ready.
pub(crate) fn arm(id: i64, interest: PollInterest) -> Armed {
    let socket = handle_bits(interest.socket);
    // SAFETY: the stdlib `Socket` / `ServerSocket` keeps the handle open until
    // the last key armed on it leaves, and a descriptor abandoned with keys
    // still armed is released whole on the arming thread before it closes —
    // so the registration never outlives the handle. The reactor only borrows
    // it to register.
    let armed = armed_of(unsafe { axle_reactor_arm(id, socket, i32::from(interest.write)) });
    if armed == Armed::Watching {
        ArmedKey { key: id, socket }.note_armed();
    }
    armed
}

/// Re-arm `id`'s handle after a oneshot notification that did not complete the
/// op (`WouldBlock`), so it fires again when the handle is next ready.
pub(crate) fn rearm(id: i64, interest: PollInterest) -> Armed {
    let socket = handle_bits(interest.socket);
    // SAFETY: as [`arm`].
    let armed = armed_of(unsafe { axle_reactor_rearm(id, socket, i32::from(interest.write)) });
    if armed == Armed::Watching {
        ArmedKey { key: id, socket }.note_armed();
    }
    armed
}

/// Drop **one** waiter's registration: the op keyed `key` settled (`Done`) or
/// was cancelled, and the descriptor keeps whatever other waiters are armed on
/// it. The last one is what unregisters the descriptor. Idempotent.
pub(crate) fn disarm_key(key: i64, socket: RawSocketHandle) {
    let socket = handle_bits(socket);
    // SAFETY: a plain scalar pair across the boundary; the reactor
    // dereferences nothing.
    unsafe { axle_reactor_disarm_key(key, socket) };
    ArmedKey { key, socket }.note_released();
}

/// Drop `socket`'s registration on this thread's queue as a whole — every
/// waiter armed on it — and forget its keys. Idempotent.
fn release_whole(socket: i64) {
    // SAFETY: a plain scalar across the boundary; the reactor dereferences
    // nothing.
    unsafe { axle_reactor_disarm(socket) };
    abandon::note_socket_released(socket);
}

/// The descriptor-level release the stdlib socket seam owes a handle before it
/// closes it: this thread's registration on `socket`, every key with it.
///
/// This thread's only: a pending future is the last owner of its socket and is
/// dropped by the carrier that settles it, so another thread has nothing of its
/// own to drop. Idempotent. It does purge close notices on every thread, and
/// the socket's closed mark: the number is about to be reused, and a stale
/// notice or mark would close its next owner.
#[no_mangle]
pub extern "C" fn axle_io_release_socket(socket: i64) {
    release_whole(socket);
    abandon::purge_retired(socket);
}

/// `socket` was closed while IO futures may still be parked on it.
///
/// Only the arming carriers may touch those futures, so this posts the socket
/// to every event-loop thread ([`abandon`]); each one's next [`wait_ready`]
/// answers its keys as ready, and the futures settle with the raise their
/// awaiters catch. The socket also keeps a closed mark until its last owner
/// releases it, which a thread arming it before it has a mailbox to post to
/// reads instead. Safe from any thread.
#[no_mangle]
pub extern "C" fn axle_io_abandon_socket(socket: i64) {
    abandon::post_abandoned(socket);
}

/// [`axle_io_release_socket`] on a typed handle — the contract tests' spelling.
#[cfg(test)]
pub(crate) fn disarm(socket: RawSocketHandle) {
    release_whole(handle_bits(socket));
}

/// Forget one registration the queue has already dropped on its own — a
/// re-point it refused ([`Armed::Unwatched`]) — and answer every key the
/// descriptor still held.
///
/// The queue dropped the descriptor **whole**, so every sibling key is
/// unwatched too, and the caller settles each.
pub(crate) fn forget_dropped(socket: RawSocketHandle) -> Vec<i64> {
    abandon::note_socket_released(handle_bits(socket));
    // SAFETY: a null `out` is the documented "count alone" form — the reactor
    // dereferences no pointer and drops nothing.
    let held = unsafe { axle_reactor_forget_dropped(handle_bits(socket), ptr::null_mut(), 0) };
    let Ok(held) = usize::try_from(held) else {
        return Vec::new();
    };
    if held == 0 {
        return Vec::new();
    }
    let mut keys = vec![0i64; held];
    // SAFETY: `keys` is live and exactly `held` `i64`s long — the count the
    // query above answered for this same socket, on this single-threaded queue
    // — which is the capacity handed over; the reactor writes no more.
    let written =
        unsafe { axle_reactor_forget_dropped(handle_bits(socket), keys.as_mut_ptr(), held as i64) };
    let Ok(written) = usize::try_from(written) else {
        return Vec::new();
    };
    keys.truncate(written.min(held));
    keys
}

/// Whether this thread's queue still holds a registration for `key`.
///
/// Asked before filing a pending IO future back: a dropped key is one no later
/// event can name, so its future must be settled rather than parked again.
pub(crate) fn is_armed(id: i64) -> bool {
    // SAFETY: a scalar in, a scalar answer, and the reactor dereferences
    // nothing.
    unsafe { axle_reactor_is_armed(id) != 0 }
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
/// The keys of a socket another thread abandoned since the last wait come
/// first, and the wait does not block then: a closed socket may never report
/// readiness.
pub(crate) fn wait_ready(timeout: Duration, out: &mut Vec<i64>) {
    let abandoned = abandon::take_abandoned_keys(release_whole);
    if !abandoned.is_empty() {
        out.extend(abandoned);
        return;
    }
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
        // Leaving `out` untouched re-parks; the registrations persist.
        return;
    };
    if let Some(keys) = batch.get(..ready.min(IO_READY_BATCH)) {
        out.extend_from_slice(keys);
    }
}

/// A handle no event queue will accept, standing in for the refusals a test
/// cannot arrange on a live handle.
///
/// **Not** the all-ones `INVALID_SOCKET`, which the queue asserts against
/// rather than refusing, nor a negative fd, for the same reason. Spelled from
/// the narrow handle's maximum so it survives the cast on both widths.
#[cfg(test)]
pub(crate) const UNACCEPTABLE: RawSocketHandle = (i32::MAX - 0xF) as RawSocketHandle;

/// `timeout` in whole nanoseconds, clamped rather than wrapped.
///
/// Unreachable under the scheduler's cap, and a clamp rather than an `as` cast
/// because a wrap would turn one long park into a spin.
fn saturating_nanos(timeout: Duration) -> u64 {
    u64::try_from(timeout.as_nanos()).unwrap_or(u64::MAX)
}

/// Close this thread's event queue and release its event buffer. Called by
/// [`crate::thread_teardown::run`]; a thread that never armed a handle has
/// neither.
pub(crate) fn teardown() {
    abandon::teardown();
    // SAFETY: no arguments, no answer.
    unsafe { axle_reactor_teardown() }
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};
    use std::time::Duration;

    use super::{arm, forget_dropped, has_armed, rearm, teardown, wait_ready, Armed, UNACCEPTABLE};
    use crate::coro::{PollInterest, RawSocketHandle};

    fn refused() -> PollInterest {
        PollInterest {
            socket: UNACCEPTABLE,
            write: false,
        }
    }

    /// A readability interest on a live `socket`.
    fn readable(socket: RawSocketHandle) -> PollInterest {
        PollInterest {
            socket,
            write: false,
        }
    }

    /// A connected TCP pair on the loopback — two live descriptors, so the
    /// queue is asked about a registration that exists.
    fn socket_pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a loopback listener");
        let port = listener
            .local_addr()
            .expect("the listener's address")
            .port();
        let client = TcpStream::connect(("127.0.0.1", port)).expect("the loopback connection");
        let (server, _) = listener.accept().expect("the accepted connection");
        (client, server)
    }

    /// The raw handle the reactor registers for `stream`.
    #[cfg(unix)]
    fn handle_of(stream: &TcpStream) -> RawSocketHandle {
        use std::os::fd::AsRawFd;
        stream.as_raw_fd()
    }

    /// See the unix arm above.
    #[cfg(not(unix))]
    fn handle_of(stream: &TcpStream) -> RawSocketHandle {
        use std::os::windows::io::AsRawSocket;
        stream.as_raw_socket()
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
    ///
    /// A live descriptor, because a refused handle never reaches the
    /// count-then-fill hand-back and every later assertion would be vacuous.
    #[test]
    fn test_forget_dropped_never_leaves_a_phantom_registration() {
        const FIRST: i64 = 0xC_3001;
        const SECOND: i64 = 0xC_3002;

        let (client, _peer) = socket_pair();
        let socket = handle_of(&client);
        assert_eq!(arm(FIRST, readable(socket)), Armed::Watching);
        assert_eq!(arm(SECOND, readable(socket)), Armed::Watching);
        assert!(
            has_armed(),
            "two live arms are one registration, and it is counted"
        );

        let dropped = forget_dropped(socket);
        assert!(
            dropped.contains(&FIRST) && dropped.contains(&SECOND),
            "the hand-back did not name the keys the descriptor held: {dropped:?}"
        );
        assert!(!has_armed());

        // And it floors at zero: a second call on a handle already forgotten is
        // a no-op, not a wrap into a count nothing can bring down.
        assert!(
            forget_dropped(socket).is_empty(),
            "a forgotten descriptor still held keys"
        );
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
