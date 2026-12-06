//! One event queue per event-loop thread, and what arms and drains it.
//!
//! # Pipeline role
//!
//! The reactor proper. A pending IO future *arms* its handle here — oneshot,
//! keyed by the future's `i64` — and [`wait`] blocks until one or more fire,
//! yielding **only** their keys: O(ready), not O(pending). The caller attempts
//! just those, re-arms a still-blocked one and releases a settled one on its
//! own key. One queue **per thread**: each event loop runs over its own task
//! table and its own queue, so the N loops of a carrier-per-core server never
//! contend — no dispatcher, no lock between loops.
//!
//! # Entry / exit invariants
//!
//! Entry: a **set** of pending futures may watch one handle. The operating
//! system's queue holds a single registration per descriptor with a single
//! word of user data, so that word carries a key the registration resolves back
//! through — the descriptor's identity, which no later arm moves — and the
//! waiters are [`WAITERS`]: descriptor to the keys armed on it, and key back to
//! the descriptor a ready event names. A ready descriptor wakes **every** key in
//! its set, not only the one the word holds, because readiness is the only thing
//! that ever attempts a pending IO future again: a waiter no event names is one
//! no round can advance, so a key the caller's room cannot take is set aside for
//! the next wait rather than dropped — see [`serve_stranded`]. One descriptor is
//! one registration and one interest, the **union** of the directions its keys
//! ask for ([`crate::waiters::Interest`]), and a key that leaves narrows it.
//!
//! Exit: every answer is total. The operating system can refuse to create a
//! queue (descriptor exhaustion) and can refuse a registration; both are
//! reported as [`Watch::Unwatched`] and never as a panic, because the caller
//! is across a C boundary where a panic is undefined behaviour and where
//! saying "nothing watches this" lets the operation raise something a program
//! can catch.
//!
//! Every TLS access below is `try_with`, not `with`: `with` is
//! `try_with().expect(…)`, and that panicking `std` entry point pulls the panic
//! hook, the DWARF reader and the demangler into every binary an archive is
//! linked into. Each site answers the same way when TLS is gone: no queue.

use core::cell::Cell;
use core::num::NonZeroUsize;
use core::time::Duration;

use polling::{Event, Events};

use crate::ids::{ReadyKey, SocketHandle};
use crate::platform;
use crate::poller::{self, with_poller};
use crate::slot::Slot;
use crate::waiters::{AfterRemove, ArmedWaiters, Direction, Interest, Join};

thread_local! {
    /// Reusable event buffer, cleared and refilled each wait so nothing ever
    /// scans more than the OS reported ready.
    static EVENTS: Slot<Events> = const { Slot::new() };
    /// Live registrations on THIS thread's queue, counted by **descriptor**:
    /// the driver reads it to tell "IO pending" (wait on the queue) from
    /// "nothing to watch" (sleep, or block on an offload) without walking the
    /// task table, and that is a question per handle rather than per waiter. A
    /// plain `Cell` — one loop owns it, so there is nothing to synchronise.
    static ARMED: Cell<usize> = const { Cell::new(0) };
    /// Which keys are armed on which descriptor — see [`ArmedWaiters`].
    static WAITERS: Slot<ArmedWaiters> = const { Slot::new() };
    /// Keys a wait could not hand back because its room ran out. The event that
    /// named them is already consumed, so no later wait would name them again;
    /// the next [`wait`] serves them first — see [`serve_stranded`].
    static STRANDED: Slot<Vec<ReadyKey>> = const { Slot::new() };
}

/// Whether a handle came out of [`arm`] / [`rearm`] actually being watched.
///
/// The answer is the caller's obligation, not a diagnostic: a round touches
/// only what the queue names, so a future nothing watches is one no round can
/// advance. Every caller settles such a future instead of leaving it pending.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Watch {
    /// The queue holds a registration; a readiness event will name the key.
    Watching,
    /// Nothing watches the handle — this thread has no queue, or the queue
    /// refused the registration.
    Unwatched,
}

/// Run `f` against this thread's waiter index.
///
/// `None` is "this thread has no queue" — see [`crate::poller::with_poller`].
fn with_waiters<R>(f: impl FnOnce(&mut ArmedWaiters) -> R) -> Option<R> {
    WAITERS
        .try_with(|slot| slot.with(ArmedWaiters::new, f))
        .ok()
}

/// The `polling` interest for `interest`'s directions, tagged with the key
/// [`wait`] hands back so the caller knows which futures fired.
fn event_of(key: ReadyKey, interest: Interest) -> Event {
    let key = key.0 as usize;
    match interest {
        Interest::Read => Event::readable(key),
        Interest::Write => Event::writable(key),
        Interest::Both => Event::all(key),
    }
}

/// Register `socket` for a single readiness notification, tagged `key`.
///
/// A handle already carrying a registration takes `key` into its set of
/// waiters. The kernel's word stays the descriptor's identity, but the interest
/// widens to the set's union, or a waiter whose direction no other key shares
/// is never named.
pub(crate) fn arm(key: ReadyKey, socket: SocketHandle, direction: Direction) -> Watch {
    match with_waiters(|w| w.add(socket, key, direction)).unwrap_or(Join::Refused) {
        Join::Widened { word, interest } => confirm_join(key, socket, word, interest),
        // The interest is unchanged, but the kernel is still asked: it alone
        // knows whether the descriptor is open, and its refusal is what settles
        // the waiters a closed one stranded.
        Join::Added => {
            let Some((word, interest)) = with_waiters(|w| w.rekey(socket, key)).unwrap_or(None)
            else {
                return Watch::Unwatched;
            };
            confirm_join(key, socket, word, interest)
        }
        Join::Refused => Watch::Unwatched,
        Join::Unregistered => register_first(key, socket, direction),
    }
}

/// Re-point `socket`'s registration and answer whether the kernel took it; a
/// refusal backs `key` out and leaves the siblings for [`forget_dropped`].
///
/// The back-out is a full release of `key`: when it was the descriptor's only
/// waiter the registration and its count go with it, or the driver would wait
/// on a queue that holds nothing.
fn confirm_join(key: ReadyKey, socket: SocketHandle, word: ReadyKey, interest: Interest) -> Watch {
    match with_poller(|p| platform::modify(p, socket, event_of(word, interest))) {
        Some(Ok(())) => Watch::Watching,
        _ => {
            disarm_key(key, socket);
            Watch::Unwatched
        }
    }
}

/// Register a descriptor the queue does not yet hold, and record `key` as the
/// waiter that opened it with the direction it asked for.
fn register_first(key: ReadyKey, socket: SocketHandle, direction: Direction) -> Watch {
    let interest = match direction {
        Direction::Write => Interest::Write,
        Direction::Read => Interest::Read,
    };
    // SAFETY: the caller owns `socket`, and the registration is dropped before
    // the handle is closed: by the last key's release, or by the `Sock` drop
    // reaching [`super::axle_reactor_disarm`] before its close — see
    // `platform`'s module header.
    match with_poller(|p| unsafe { platform::add(p, socket, event_of(key, interest)) }) {
        Some(Ok(())) => {
            if with_waiters(|w| w.open(socket, key, direction)).unwrap_or(false) {
                let _ = ARMED.try_with(|a| a.set(a.get() + 1));
                Watch::Watching
            } else {
                // An event naming a descriptor the index cannot resolve wakes
                // nobody, so the registration is dropped and the arm refused.
                let _ = with_poller(|p| platform::delete(p, socket));
                Watch::Unwatched
            }
        }
        // A handle the queue will not take, or no queue at all.
        _ => Watch::Unwatched,
    }
}

/// Re-point `socket`'s registration after a oneshot fired without completing
/// the operation, so it fires again when the handle is next ready.
///
/// The interest is the union of the set's directions, each key keeping the one
/// it armed with: a call that took the caller's word for the whole registration
/// would drop every sibling whose direction differs.
pub(crate) fn rearm(key: ReadyKey, socket: SocketHandle) -> Watch {
    // The word the kernel keeps must resolve to this descriptor — see
    // [`ArmedWaiters::rekey`].
    let Some((user_data, interest)) = with_waiters(|w| w.rekey(socket, key)).unwrap_or(None) else {
        // Refused rather than resurrected: a registration the count does not
        // know about would leave the driver waiting on a queue it thinks empty.
        return Watch::Unwatched;
    };
    match with_poller(|p| platform::modify(p, socket, event_of(user_data, interest))) {
        Some(Ok(())) => Watch::Watching,
        // The oneshot stays spent: this handle will not fire again.
        _ => Watch::Unwatched,
    }
}

/// Drop `socket`'s whole registration — every key armed on it — and the
/// descriptor's count with it. Idempotent: a descriptor the queue does not
/// hold is left alone. [`disarm_key`] is the per-waiter release an operation
/// that settles reaches.
pub(crate) fn disarm(socket: SocketHandle) {
    if with_waiters(|w| w.close(socket))
        .unwrap_or_default()
        .is_empty()
    {
        return;
    }
    // Best effort: the platform may already have dropped it. The count follows
    // the index, which is what the descriptors were counted in.
    let _ = with_poller(|p| platform::delete(p, socket));
    let _ = ARMED.try_with(|a| a.set(a.get().saturating_sub(1)));
}

/// Release **one** waiter: the operation keyed `key` settled or was cancelled,
/// and the descriptor keeps whatever other keys are armed on it.
///
/// The platform release and the count belong to the descriptor, so they happen
/// only with its **last** key; closing earlier would strand every sibling.
/// Idempotent: a descriptor that does not hold `key` is left alone.
///
/// A descriptor left with siblings narrows its interest to theirs: left as
/// wide, it would keep naming a permanently ready direction nobody waits on,
/// re-arming the oneshot without end.
pub(crate) fn disarm_key(key: ReadyKey, socket: SocketHandle) {
    match with_waiters(|w| w.close_key(socket, key)) {
        Some(Some(AfterRemove::Siblings { word, interest })) => {
            let _ = with_poller(|p| platform::modify(p, socket, event_of(word, interest)));
        }
        Some(Some(AfterRemove::Last)) => {
            let _ = with_poller(|p| platform::delete(p, socket));
            let _ = ARMED.try_with(|a| a.set(a.get().saturating_sub(1)));
        }
        // No registration, or no such key on it: nothing to release.
        _ => {}
    }
}

/// Forget a registration the queue no longer holds — a re-point it refused —
/// and answer every key the descriptor still held.
///
/// The queue dropped the descriptor **whole**, so its siblings are unwatched
/// too; they come back here so the caller settles each.
///
/// [`disarm`] cannot count this case: the delete it keys its decrement on fails
/// for the same reason the re-point did. The count still comes down, **once**
/// per descriptor, or [`has_armed`] reports a handle nothing watches and the
/// loop waits out its full park every round.
pub(crate) fn forget_dropped(socket: SocketHandle) -> Vec<ReadyKey> {
    let dropped = with_waiters(|w| w.close(socket)).unwrap_or_default();
    if dropped.is_empty() {
        return dropped;
    }
    let _ = ARMED.try_with(|a| a.set(a.get().saturating_sub(1)));
    dropped
}

/// [`forget_dropped`] into a caller's buffer, all or nothing: answers how many
/// keys the descriptor held, and only when `out` holds all of them are they
/// written and the registration forgotten.
///
/// A buffer too small answers the full count and drops nothing, so the caller
/// sizes a second try from it: a key dropped without being handed back is one
/// no round can ever settle.
pub(crate) fn forget_dropped_into(socket: SocketHandle, out: &mut [ReadyKey]) -> usize {
    let held = keys_armed_on(socket);
    if held == 0 || held > out.len() {
        return held;
    }
    let dropped = forget_dropped(socket);
    let Some(room) = out.get_mut(..dropped.len()) else {
        return dropped.len();
    };
    room.copy_from_slice(&dropped);
    dropped.len()
}

/// How many keys are armed on `socket` — the count the caller sizes its buffer
/// from before [`forget_dropped`] hands them over.
pub(crate) fn keys_armed_on(socket: SocketHandle) -> usize {
    with_waiters(|w| w.armed_on(socket)).unwrap_or(0)
}

/// Whether the queue still resolves `key` — its own waiter, or the word a live
/// registration is named by.
///
/// Asked before filing a pending IO future back: a key the queue no longer
/// holds is one no event will name, so its future is settled instead.
pub(crate) fn is_armed(key: ReadyKey) -> bool {
    with_waiters(|w| w.is_armed(key)).unwrap_or(false)
}

/// Whether at least one registration is live on THIS thread's queue.
pub(crate) fn has_armed() -> bool {
    ARMED.try_with(|a| a.get()).unwrap_or(0) != 0
}

/// Block up to `timeout` for registered IO to become ready, writing each ready
/// key into `out` and answering how many were written.
///
/// Never writes more than `out.len()`. One event fans out to every key armed on
/// its descriptor, so the room can run out inside one set; a key that does not
/// fit is set aside rather than dropped, since its oneshot event is spent, and
/// the next wait serves it first — see [`serve_stranded`].
pub(crate) fn wait(timeout: Duration, out: &mut [ReadyKey]) -> usize {
    if out.is_empty() {
        // Oneshot: a notification with nowhere to go never comes again.
        return 0;
    }
    let mut written = serve_stranded(out);
    if written == out.len() {
        return written;
    }
    let served = written;
    // Keys in hand are work for the caller: only poll for what else is ready.
    let timeout = if written > 0 { Duration::ZERO } else { timeout };
    // The event buffer is built to this size once; a later, smaller `out` is
    // bounded by the copy loop rather than by a rebuild.
    let Some(capacity) = NonZeroUsize::new(out.len()) else {
        return written;
    };
    EVENTS
        .try_with(|slot| {
            slot.with(
                || Events::with_capacity(capacity),
                |events| {
                    events.clear();
                    // A refused wait writes nothing; the registrations persist,
                    // so the caller re-parks with no lost wakeup.
                    if !matches!(with_poller(|p| p.wait(events, Some(timeout))), Some(Ok(_))) {
                        return written;
                    }
                    for ev in events.iter() {
                        let _ = with_waiters(|w| {
                            for key in w.waiters_of(ReadyKey(ev.key as i64)) {
                                // Already served from the set-aside list: a
                                // sibling's release re-armed the oneshot.
                                if out.get(..served).is_some_and(|s| s.contains(&key)) {
                                    continue;
                                }
                                match out.get_mut(written) {
                                    Some(room) => {
                                        *room = key;
                                        written += 1;
                                    }
                                    // The event naming this key is spent, so only
                                    // a later wait can still hand it to a caller.
                                    None => strand(key),
                                }
                            }
                        });
                    }
                    written
                },
            )
        })
        .unwrap_or(written)
}

/// Serve the keys a previous [`wait`] could not hand back, answering how many
/// now fit in `out`.
///
/// A key that is no longer armed settled while it was set aside — its future
/// released it — and is dropped rather than handed to a caller that no longer
/// holds it. A key past the end of `out` stays set aside for the next wait.
fn serve_stranded(out: &mut [ReadyKey]) -> usize {
    STRANDED
        .try_with(|slot| {
            slot.with(Vec::new, |stranded| {
                let mut written = 0;
                stranded.retain(|key| {
                    if written == out.len() {
                        return true;
                    }
                    if !with_waiters(|w| w.is_armed(*key)).unwrap_or(false) {
                        return false;
                    }
                    out[written] = *key;
                    written += 1;
                    false
                });
                written
            })
        })
        .unwrap_or(0)
}

/// Set `key` aside for a later [`wait`] — see [`serve_stranded`].
fn strand(key: ReadyKey) {
    let _ = STRANDED.try_with(|slot| slot.with(Vec::new, |keys| keys.push(key)));
}

/// Close this thread's queue and release its event buffer and waiter index.
///
/// The count dies with the registrations: left standing, [`has_armed`] would
/// make a thread that keeps working after teardown wait out its full park on an
/// empty queue every round.
pub(crate) fn teardown() {
    let _ = EVENTS.try_with(Slot::clear);
    let _ = WAITERS.try_with(Slot::clear);
    let _ = STRANDED.try_with(Slot::clear);
    poller::teardown();
    let _ = ARMED.try_with(|a| a.set(0));
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::Duration;

    use super::{
        arm, disarm, disarm_key, forget_dropped, forget_dropped_into, has_armed, is_armed, rearm,
        teardown, wait, Direction, Watch, ARMED,
    };
    use crate::ids::{ReadyKey, SocketHandle};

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
    const UNACCEPTABLE: SocketHandle = SocketHandle((i32::MAX - 0xF) as i64);

    /// Open a connected TCP pair on the loopback: two live descriptors, one
    /// write end and one read end, with nothing else in the process holding
    /// them.
    ///
    /// A real descriptor is the only way to ask what the queue does with a
    /// registration the kernel *does* accept; the sentinel above covers the
    /// refusal path and nothing beyond it.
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

    /// The raw handle the queue registers for `stream`.
    #[cfg(unix)]
    fn handle_of(stream: &TcpStream) -> SocketHandle {
        use std::os::fd::AsRawFd;
        SocketHandle(stream.as_raw_fd() as i64)
    }

    /// See the unix arm above.
    #[cfg(not(unix))]
    fn handle_of(stream: &TcpStream) -> SocketHandle {
        use std::os::windows::io::AsRawSocket;
        SocketHandle(stream.as_raw_socket() as i64)
    }

    /// A refused registration must say so: a caller told `Watching` for a
    /// handle nothing watches would file its future and wait forever.
    #[test]
    fn test_arm_reports_unwatched_when_the_queue_refuses_the_handle() {
        assert_eq!(
            arm(ReadyKey(1), UNACCEPTABLE, Direction::Read),
            Watch::Unwatched
        );
        assert_eq!(rearm(ReadyKey(1), UNACCEPTABLE), Watch::Unwatched);
        assert!(
            !has_armed(),
            "a registration the queue refused must not be counted as armed"
        );
        teardown();
    }

    /// A join on a descriptor the kernel has dropped is refused, and the
    /// refused key backs out while its sibling stays for `forget_dropped`.
    #[cfg(unix)]
    #[test]
    fn test_a_join_on_a_descriptor_the_kernel_dropped_is_refused() {
        teardown();
        let (client, _peer) = socket_pair();
        let socket = handle_of(&client);
        assert_eq!(arm(ReadyKey(1), socket, Direction::Read), Watch::Watching);

        drop(client);
        assert_eq!(
            arm(ReadyKey(2), socket, Direction::Read),
            Watch::Unwatched,
            "a descriptor closed under its waiters must not be joined as watched"
        );
        assert_eq!(
            forget_dropped(socket),
            vec![ReadyKey(1)],
            "the refused key backs out; the sibling on it is handed back"
        );
        teardown();
    }

    /// The same key armed again on a descriptor the kernel dropped is the set's
    /// only waiter, so its back-out releases the whole registration and the
    /// count with it.
    #[cfg(unix)]
    #[test]
    fn test_a_refused_rejoin_of_the_only_key_releases_the_count() {
        teardown();
        let (client, _peer) = socket_pair();
        let socket = handle_of(&client);
        assert_eq!(arm(ReadyKey(1), socket, Direction::Read), Watch::Watching);

        drop(client);
        assert_eq!(
            arm(ReadyKey(1), socket, Direction::Read),
            Watch::Unwatched,
            "a descriptor closed under its only waiter must not be rejoined as watched"
        );
        assert!(
            !has_armed(),
            "the registration left with its last key, so nothing is armed"
        );
        teardown();
    }

    /// Forgetting a registration the queue already dropped brings the count
    /// back down — what `disarm`, keyed on a delete that fails here, cannot do.
    ///
    /// A live descriptor: a handle the queue never took makes both the
    /// hand-back and the count vacuous.
    #[test]
    fn test_forget_dropped_never_leaves_a_phantom_registration() {
        const FIRST: ReadyKey = ReadyKey(0xB_1001);
        const SECOND: ReadyKey = ReadyKey(0xB_1002);

        teardown();
        let (client, _peer) = socket_pair();
        let socket = handle_of(&client);
        assert_eq!(arm(FIRST, socket, Direction::Read), Watch::Watching);
        assert_eq!(arm(SECOND, socket, Direction::Read), Watch::Watching);
        assert!(
            has_armed(),
            "two live arms are one registration, and it is counted"
        );

        let dropped = forget_dropped(socket);
        assert!(
            dropped.contains(&FIRST) && dropped.contains(&SECOND),
            "forget_dropped did not hand back the keys the descriptor held: {dropped:?}"
        );
        assert!(!has_armed());

        // And it floors at zero: a second call on a handle already forgotten
        // is a no-op, not a wrap into a count nothing can bring down.
        assert!(
            forget_dropped(socket).is_empty(),
            "a forgotten descriptor still held keys"
        );
        assert!(!has_armed());
        teardown();
    }

    /// One descriptor, one registration, one interest — and that interest has
    /// to cover the direction of **every** key armed on it.
    ///
    /// A reader opens the registration, a writer joins it: an interest taken
    /// from the opener alone leaves the writer unnamed however ready the
    /// socket is.
    ///
    /// A freshly connected socket is writable, so the writer's half needs no
    /// byte from the peer; the reader's turn is the second half.
    #[test]
    fn test_two_arms_on_one_descriptor_watch_both_directions() {
        const READER: ReadyKey = ReadyKey(0xD_0001);
        const WRITER: ReadyKey = ReadyKey(0xD_0002);

        teardown();
        let (client, mut peer) = socket_pair();
        let socket = handle_of(&client);
        assert_eq!(arm(READER, socket, Direction::Read), Watch::Watching);
        assert_eq!(arm(WRITER, socket, Direction::Write), Watch::Watching);

        let mut out = [ReadyKey(0); 8];
        let ready = wait(Duration::from_secs(5), &mut out);
        assert!(
            out[..ready].contains(&WRITER),
            "the writer's direction was dropped when it joined the reader's \
             registration: {:?}",
            &out[..ready]
        );

        // The oneshot is spent by the event above; re-arm it as a round's
        // would-block path does, then make the socket readable.
        assert_eq!(rearm(READER, socket), Watch::Watching);
        peer.write_all(&[0x5A]).expect("a byte on the peer end");
        let mut named = [ReadyKey(0); 8];
        let ready = wait(Duration::from_secs(5), &mut named);
        assert!(
            named[..ready].contains(&READER),
            "the reader's direction was dropped when the writer joined: {:?}",
            &named[..ready]
        );

        disarm(socket);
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

    /// The question a round asks before filing a pending future back answers
    /// what the queue holds, not what the caller hopes.
    ///
    /// A released key and the keys of a forgotten descriptor are not resolved.
    /// A guard stuck at `true` would park those futures for good; one stuck at
    /// `false` would settle live ones.
    #[test]
    fn test_is_armed_follows_the_keys_the_queue_resolves() {
        const WORD: ReadyKey = ReadyKey(0xE_0001);
        const SIBLING: ReadyKey = ReadyKey(0xE_0002);

        teardown();
        assert!(
            !is_armed(WORD),
            "a key the queue never took answered as armed"
        );
        let (client, _peer) = socket_pair();
        let socket = handle_of(&client);
        assert_eq!(arm(WORD, socket, Direction::Read), Watch::Watching);
        assert_eq!(arm(SIBLING, socket, Direction::Read), Watch::Watching);
        assert!(is_armed(WORD) && is_armed(SIBLING));

        disarm_key(SIBLING, socket);
        assert!(
            !is_armed(SIBLING),
            "a released key was still resolved by the queue"
        );
        assert!(
            is_armed(WORD),
            "releasing one waiter dropped its sibling's key"
        );

        disarm(socket);
        assert!(
            !is_armed(WORD),
            "a key of a forgotten descriptor was still resolved"
        );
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
        let mut out = [ReadyKey(0); 4];
        assert_eq!(wait(Duration::from_millis(1), &mut out), 0);
        teardown();
    }

    /// Two waiters on one descriptor are two waiters: the descriptor becoming
    /// ready names **both** keys, not only the one the registration's
    /// user-data word holds.
    ///
    /// The kernel holds one word per registration; reporting just that word
    /// would strand every other waiter. Both keys are asserted because the
    /// stranding satisfies an assertion on either one alone.
    #[test]
    fn test_a_ready_descriptor_wakes_every_key_armed_on_it() {
        const FIRST: ReadyKey = ReadyKey(0x6_0001);
        const SECOND: ReadyKey = ReadyKey(0x6_0002);

        teardown();
        let (client, mut peer) = socket_pair();
        let socket = handle_of(&client);
        assert_eq!(
            arm(FIRST, socket, Direction::Read),
            Watch::Watching,
            "the first arm must register a live handle"
        );
        assert_eq!(
            arm(SECOND, socket, Direction::Read),
            Watch::Watching,
            "a second arm on a live handle must be watched, not re-pointed"
        );
        assert!(
            has_armed(),
            "two waiters on one descriptor are one registration, and it is armed"
        );

        peer.write_all(&[0x5A]).expect("a byte on the peer end");
        let mut out = [ReadyKey(0); 8];
        let ready = wait(Duration::from_secs(5), &mut out);
        let named = &out[..ready];
        assert!(
            named.contains(&FIRST),
            "the first waiter was not named: {named:?}"
        );
        assert!(
            named.contains(&SECOND),
            "the second waiter was not named: {named:?}"
        );

        disarm(socket);
        teardown();
    }

    /// The armed count is per descriptor, not per waiter: one `disarm` brings
    /// it back to zero however many keys were armed on the handle, and it
    /// really unregisters — a re-arm of either key is refused afterwards.
    ///
    /// A count that followed the keys would leave `has_armed` true after the
    /// handle was dropped, and the driver would wait on a queue that reports
    /// nothing every round instead of sleeping or blocking on an offload.
    #[test]
    fn test_disarm_of_a_handle_with_two_armed_keys_counts_once() {
        const FIRST: ReadyKey = ReadyKey(0x7_0001);
        const SECOND: ReadyKey = ReadyKey(0x7_0002);

        teardown();
        let (client, mut peer) = socket_pair();
        let socket = handle_of(&client);
        assert_eq!(arm(FIRST, socket, Direction::Read), Watch::Watching);
        assert_eq!(arm(SECOND, socket, Direction::Read), Watch::Watching);

        disarm(socket);
        assert!(
            !has_armed(),
            "one descriptor is one registration, and one disarm removes it"
        );
        assert_eq!(
            rearm(FIRST, socket),
            Watch::Unwatched,
            "a disarmed descriptor was still re-pointable"
        );
        assert_eq!(
            rearm(SECOND, socket),
            Watch::Unwatched,
            "a disarmed descriptor was still re-pointable"
        );

        peer.write_all(&[0x5A]).expect("a byte on the peer end");
        let mut out = [ReadyKey(0); 8];
        assert_eq!(
            wait(Duration::from_millis(50), &mut out),
            0,
            "a disarmed descriptor was still named ready"
        );

        teardown();
    }

    /// A descriptor carries a **set** of waiters, and one of them settling
    /// must not take its siblings' registration with it.
    ///
    /// A release that closed the descriptor would leave every sibling of the
    /// settled key unwatched for good.
    ///
    /// The sibling's wake is asked of the platform, not of the index: the
    /// kernel names the descriptor by the word its registration opened with,
    /// so that word has to keep resolving while any waiter is still armed.
    #[test]
    fn test_disarm_key_of_one_waiter_leaves_its_sibling_armed() {
        const SETTLED: ReadyKey = ReadyKey(0x8_0001);
        const SIBLING: ReadyKey = ReadyKey(0x8_0002);

        teardown();
        let (client, mut peer) = socket_pair();
        let socket = handle_of(&client);
        assert_eq!(arm(SETTLED, socket, Direction::Read), Watch::Watching);
        assert_eq!(arm(SIBLING, socket, Direction::Read), Watch::Watching);

        disarm_key(SETTLED, socket);

        // The settled key is no longer a waiter, and it does not come back:
        // the registration is still live, and this key is not in its set.
        assert_eq!(
            arm(SETTLED, socket, Direction::Read),
            Watch::Unwatched,
            "the settled key was re-registered on a descriptor that never left"
        );

        // The sibling is still armed, and the descriptor is still registered:
        // making it readable names the sibling, and names the settled key to
        // nobody.
        assert!(
            has_armed(),
            "one waiter settling unregistered the whole descriptor"
        );
        peer.write_all(&[0x5A]).expect("a byte on the peer end");
        let mut out = [ReadyKey(0); 8];
        let ready = wait(Duration::from_secs(5), &mut out);
        let named = &out[..ready];
        assert!(
            named.contains(&SIBLING),
            "the sibling waiter was not woken: {named:?}"
        );
        assert!(
            !named.contains(&SETTLED),
            "the settled key was named ready: {named:?}"
        );

        // And the descriptor comes down with its last key, and only then.
        disarm_key(SIBLING, socket);
        assert!(
            !has_armed(),
            "the last key did not release the descriptor's registration"
        );
        assert_eq!(
            rearm(SIBLING, socket),
            Watch::Unwatched,
            "a released descriptor was still re-pointable"
        );

        teardown();
    }

    /// A wait whose room runs out must not strand the keys it could not take:
    /// the event that named their descriptor is consumed, so nothing else would
    /// ever name them, and the next wait has to serve them.
    ///
    /// Two keys on one ready descriptor and room for one: the wait hands back
    /// one and the caller's attempt settles it. Releasing that key re-points
    /// the registration for its sibling, so the byte is read off first: the
    /// re-armed oneshot then has nothing to fire on, and only a key set aside
    /// by the first wait is left to answer the second.
    #[test]
    fn test_a_truncated_wait_leaves_no_waiter_stranded() {
        const FIRST: ReadyKey = ReadyKey(0x9_0001);
        const SECOND: ReadyKey = ReadyKey(0x9_0002);

        teardown();
        let (mut client, mut peer) = socket_pair();
        let socket = handle_of(&client);
        assert_eq!(arm(FIRST, socket, Direction::Read), Watch::Watching);
        assert_eq!(arm(SECOND, socket, Direction::Read), Watch::Watching);

        peer.write_all(&[0x5A]).expect("a byte on the peer end");

        let mut room = [ReadyKey(0); 1];
        assert_eq!(
            wait(Duration::from_secs(5), &mut room),
            1,
            "the ready descriptor named no key"
        );
        let settled = room[0];
        assert!(
            settled == FIRST || settled == SECOND,
            "the wait named a key nobody armed: {:#x}",
            settled.0
        );

        // The attempt completes: it takes the byte, and its key leaves the
        // descriptor's set.
        let mut byte = [0u8; 1];
        client
            .read_exact(&mut byte)
            .expect("the byte the peer wrote");
        disarm_key(settled, socket);

        let mut second = [ReadyKey(0); 1];
        assert_eq!(
            wait(Duration::from_secs(5), &mut second),
            1,
            "the key the first wait could not hand back was stranded"
        );
        assert_ne!(second[0], settled, "the settled key was named again");

        disarm(socket);
        teardown();
    }

    /// Stranded keys are work in hand: a wait that served some and has room
    /// left polls the queue for what else is ready instead of parking out its
    /// timeout on an event the spent oneshot will never deliver.
    ///
    /// The byte stays unread, so the release of the first key re-points the
    /// descriptor and the poll names the stranded key a second time: the wait
    /// hands it back once, or the caller attempts one future twice.
    #[test]
    fn test_a_wait_that_served_stranded_keys_does_not_park() {
        const FIRST: ReadyKey = ReadyKey(0xC_0001);
        const SECOND: ReadyKey = ReadyKey(0xC_0002);

        teardown();
        let (client, mut peer) = socket_pair();
        let socket = handle_of(&client);
        assert_eq!(arm(FIRST, socket, Direction::Read), Watch::Watching);
        assert_eq!(arm(SECOND, socket, Direction::Read), Watch::Watching);
        peer.write_all(&[0x5A]).expect("a byte on the peer end");

        let mut room = [ReadyKey(0); 1];
        assert_eq!(wait(Duration::from_secs(5), &mut room), 1);
        disarm_key(room[0], socket);

        let mut wide = [ReadyKey(0); 4];
        let started = std::time::Instant::now();
        assert_eq!(
            wait(Duration::from_secs(5), &mut wide),
            1,
            "a stranded key was handed back twice in one wait: {wide:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the wait parked out its timeout holding a stranded key"
        );

        disarm(socket);
        teardown();
    }

    /// A buffer too small for the descriptor's keys answers the full count and
    /// drops nothing; the retry with room gets every key.
    #[test]
    fn test_forget_dropped_into_a_short_buffer_drops_nothing() {
        const FIRST: ReadyKey = ReadyKey(0xB_2001);
        const SECOND: ReadyKey = ReadyKey(0xB_2002);

        teardown();
        let (client, _peer) = socket_pair();
        let socket = handle_of(&client);
        assert_eq!(arm(FIRST, socket, Direction::Read), Watch::Watching);
        assert_eq!(arm(SECOND, socket, Direction::Read), Watch::Watching);

        let mut short = [ReadyKey(0); 1];
        assert_eq!(forget_dropped_into(socket, &mut short), 2);
        assert!(has_armed(), "a short buffer dropped the registration");
        assert!(is_armed(FIRST) && is_armed(SECOND));

        let mut full = [ReadyKey(0); 2];
        assert_eq!(forget_dropped_into(socket, &mut full), 2);
        assert!(full.contains(&FIRST) && full.contains(&SECOND));
        assert!(!has_armed());
        teardown();
    }

    /// Releasing a waiter that is **not** the descriptor's word must leave the
    /// word — and with it the registration — intact, so the descriptor stays
    /// wakeable for its remaining keys.
    ///
    /// The non-word side of `disarm_key`; the word side is
    /// [`test_disarm_key_of_one_waiter_leaves_its_sibling_armed`].
    #[test]
    fn test_disarm_key_of_a_non_word_waiter_leaves_the_word_resolving() {
        const WORD: ReadyKey = ReadyKey(0xA_0001);
        const OTHER: ReadyKey = ReadyKey(0xA_0002);

        teardown();
        let (client, mut peer) = socket_pair();
        let socket = handle_of(&client);
        assert_eq!(arm(WORD, socket, Direction::Read), Watch::Watching);
        assert_eq!(arm(OTHER, socket, Direction::Read), Watch::Watching);

        disarm_key(OTHER, socket);
        assert!(
            has_armed(),
            "releasing a non-word waiter unregistered the descriptor"
        );

        peer.write_all(&[0x5A]).expect("a byte on the peer end");
        let mut out = [ReadyKey(0); 8];
        let ready = wait(Duration::from_secs(5), &mut out);
        let named = &out[..ready];
        assert!(
            named.contains(&WORD),
            "the descriptor's word was not named: {named:?}"
        );
        assert!(
            !named.contains(&OTHER),
            "the released waiter was named: {named:?}"
        );

        disarm(socket);
        teardown();
    }

    /// A released non-word waiter leaves no trace in the index, so a fresh arm
    /// takes its key again while the descriptor — and its word — stay put.
    ///
    /// A `by_key` entry left behind would refuse the re-arm as a key already
    /// armed, and a word dropped with the non-word key would leave the
    /// descriptor unresolvable.
    #[test]
    fn test_disarm_key_of_a_non_word_waiter_leaves_the_siblings_armed() {
        const WORD: ReadyKey = ReadyKey(0xA_1001);
        const OTHER: ReadyKey = ReadyKey(0xA_1002);

        teardown();
        let (client, _peer) = socket_pair();
        let socket = handle_of(&client);
        assert_eq!(arm(WORD, socket, Direction::Read), Watch::Watching);
        assert_eq!(arm(OTHER, socket, Direction::Read), Watch::Watching);

        disarm_key(OTHER, socket);
        assert!(has_armed(), "the released key was not a sibling's");
        assert_eq!(
            arm(OTHER, socket, Direction::Read),
            Watch::Watching,
            "a released non-word waiter left a trace in the index"
        );
        assert_eq!(
            arm(WORD, socket, Direction::Read),
            Watch::Watching,
            "the word left the index with its sibling"
        );

        disarm(socket);
        teardown();
    }

    /// Forgetting a descriptor hands back **every** key it held, not just the
    /// one whose re-arm failed, so the caller can settle each rather than leave
    /// it pending forever.
    #[test]
    fn test_forget_dropped_hands_back_every_key_the_descriptor_held() {
        const FIRST: ReadyKey = ReadyKey(0xB_0001);
        const SECOND: ReadyKey = ReadyKey(0xB_0002);

        teardown();
        let (client, _peer) = socket_pair();
        let socket = handle_of(&client);
        assert_eq!(arm(FIRST, socket, Direction::Read), Watch::Watching);
        assert_eq!(arm(SECOND, socket, Direction::Read), Watch::Watching);

        let dropped = forget_dropped(socket);
        assert_eq!(
            dropped.len(),
            2,
            "a sibling was left behind by forget_dropped: {dropped:?}"
        );
        assert!(
            dropped.contains(&FIRST) && dropped.contains(&SECOND),
            "forget_dropped named the wrong keys: {dropped:?}"
        );
        assert!(
            !has_armed(),
            "the forgotten descriptor is still counted armed"
        );

        teardown();
    }
}
