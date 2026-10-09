//! The arm / rearm / disarm contract on a *live* handle, driven through a real
//! socket pair.
//!
//! The module next door ([`super::io_poller`]) is tested against a handle no
//! event queue will accept, which pins the refusal path and nothing else. Every
//! question that decides whether an event loop can lose a waiter needs a handle
//! the kernel *does* register: what a second arm on a live handle does to the
//! first waiter, what a re-arm does after a oneshot has already fired, whether
//! a disarm really unregisters or merely re-keys, and whether a wait names a
//! handle the kernel never made ready.
//!
//! # Why a socket pair and not a fake queue
//!
//! The queue is `polling` inside the separate `axle_reactor` archive, reached
//! across a C boundary, and it is linked into this crate's test binary. A fake
//! would test this module's spelling of the calls and not the reactor's
//! behaviour on them; an epoll registration is exactly what the properties
//! below are about. A connected TCP pair is the portable way to get a real
//! descriptor nothing else in the process holds.
//!
//! # What the queue answers
//!
//! A second arm on a live handle joins the descriptor's set of waiters, and a
//! ready descriptor wakes every key in the set.

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use axle_common::abi::io_symbol;

use crate::coro::{register_io, IoPollable, PollInterest, RawSocketHandle};
use crate::io_poller::{
    arm, axle_io_abandon_socket, axle_io_release_socket, disarm, has_armed, rearm, teardown,
    wait_ready, Armed, UNACCEPTABLE,
};
use crate::task_table::TaskEntry;
use crate::thread::with_tasks;

/// How long a positive expectation is given before it is reported missing.
/// Generous: it bounds a failure, and never a passing run.
const SETTLE_DEADLINE: Duration = Duration::from_secs(5);

/// How long a *negative* expectation is watched before it is believed.
///
/// A readiness event is already in the queue when the socket has data, so a
/// wait that would report it reports it on the first poll; the window is many
/// round trips wide, which is what makes the absence real rather than a lucky
/// early look.
const NEGATIVE_WINDOW: Duration = Duration::from_millis(50);

/// One `wait_ready` step of a watched window.
const POLL_STEP: Duration = Duration::from_millis(5);

/// Open a connected TCP pair on the loopback: two live descriptors, one write
/// end and one read end, with nothing else in the process holding them.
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

/// A readability interest on `socket`.
fn readable(socket: RawSocketHandle) -> PollInterest {
    PollInterest {
        socket,
        write: false,
    }
}

/// Make `handle` readable by putting a byte on the far end of its pair.
fn make_readable(peer: &mut TcpStream) {
    peer.write_all(&[0x5A]).expect("a byte on the peer end");
}

/// Wait until the queue reports at least one ready key, or `within` elapses.
fn wait_for_readiness(within: Duration) -> Vec<i64> {
    let start = Instant::now();
    loop {
        let mut ready = Vec::new();
        wait_ready(POLL_STEP, &mut ready);
        if !ready.is_empty() || start.elapsed() >= within {
            return ready;
        }
    }
}

/// Collect every key the queue reports ready inside a fixed `window`.
///
/// Accumulates rather than returning on the first event, so a claim that a key
/// is *absent* has somewhere to fail.
fn collect_ready(window: Duration) -> Vec<i64> {
    let start = Instant::now();
    let mut all = Vec::new();
    loop {
        wait_ready(POLL_STEP, &mut all);
        if start.elapsed() >= window {
            return all;
        }
    }
}

/// A fresh queue for this test.
///
/// The harness reuses worker threads, so a queue left behind by an earlier test
/// — or by one that failed before its own teardown — would otherwise be read as
/// this test's. Closing and reopening it is also what drops a registration
/// naming a socket the earlier test has since closed.
fn fresh_queue() {
    teardown();
}

/// A second arm on a handle the first already registered must not take the
/// readiness event away from the first waiter.
///
/// A re-pointed registration would leave the first task parked for good. The
/// assertion is on the *first* key: a refusal and a two-key set both pass, and
/// only the re-point that names the second key alone fails.
#[test]
fn test_second_arm_on_a_live_handle_does_not_orphan_the_first_waiter() {
    const FIRST: i64 = 0x1_0001;
    const SECOND: i64 = 0x1_0002;

    fresh_queue();
    let (client, mut peer) = socket_pair();
    let socket = handle_of(&client);
    assert_eq!(
        arm(FIRST, readable(socket)),
        Armed::Watching,
        "the first arm must register a live handle"
    );

    let second = arm(SECOND, readable(socket));
    make_readable(&mut peer);

    let ready = wait_for_readiness(SETTLE_DEADLINE);
    assert!(
        !ready.is_empty(),
        "the queue reported nothing at all for a registered, readable handle"
    );
    assert!(
        ready.contains(&FIRST),
        "the second arm answered {second:?} and the readiness event named {ready:?}: \
         the first task's registration was re-pointed away from its key, so nothing \
         will ever wake it"
    );

    disarm(socket);
    teardown();
}

/// A re-arm after a oneshot has fired re-watches the key that armed, and a key
/// that never armed on the handle is refused.
///
/// The first half is the scheduler's ordinary `WouldBlock` round trip; the
/// second, a stranger that would have to evict a live waiter to fit.
#[test]
fn test_rearm_after_a_oneshot_fired_rewatches_the_armed_key_and_refuses_a_stranger() {
    const ARMED: i64 = 0x2_0001;
    const STRANGER: i64 = 0x2_0002;

    fresh_queue();
    let (client, mut peer) = socket_pair();
    let socket = handle_of(&client);
    assert_eq!(arm(ARMED, readable(socket)), Armed::Watching);

    make_readable(&mut peer);
    let fired = wait_for_readiness(SETTLE_DEADLINE);
    assert!(
        fired.contains(&ARMED),
        "the armed oneshot never fired: {fired:?}"
    );

    assert_eq!(
        rearm(ARMED, readable(socket)),
        Armed::Watching,
        "a re-arm after a oneshot fired must find the registration to re-point"
    );
    let refired = wait_for_readiness(SETTLE_DEADLINE);
    assert!(
        refired.contains(&ARMED),
        "the re-armed handle never fired again: {refired:?}"
    );

    assert_eq!(
        rearm(STRANGER, readable(socket)),
        Armed::Unwatched,
        "a key that never armed on the handle was let re-point its registration"
    );
    assert_eq!(
        rearm(ARMED, readable(socket)),
        Armed::Watching,
        "a refused stranger took the armed key's place in the registration"
    );

    disarm(socket);
    teardown();
}

/// A re-arm on a handle that was disarmed is refused, and the refusal is the
/// truth: nothing fires.
///
/// `disarm` is a settle or a cancel. If it re-keyed the registration instead of
/// dropping it, the next wait would name a key no live future holds — and the
/// count would disagree with the queue, so the loop would wait on a queue it
/// believes is empty, or sleep on one that is not.
#[test]
fn test_rearm_of_a_disarmed_handle_is_refused_and_nothing_fires() {
    const KEY: i64 = 0x3_0001;

    fresh_queue();
    let (client, mut peer) = socket_pair();
    let socket = handle_of(&client);
    assert_eq!(arm(KEY, readable(socket)), Armed::Watching);

    disarm(socket);
    assert!(
        !has_armed(),
        "a disarmed registration must not stay counted as armed"
    );
    // The key that armed, so the refusal can only come from the registration
    // being gone: a stranger key is refused on a live one too.
    assert_eq!(
        rearm(KEY, readable(socket)),
        Armed::Unwatched,
        "a re-point of a registration that is gone must be refused, not reported as watching"
    );
    assert!(!has_armed());

    make_readable(&mut peer);
    let ready = collect_ready(NEGATIVE_WINDOW);
    assert!(
        ready.is_empty(),
        "a disarmed handle was still named as ready: {ready:?}"
    );

    teardown();
}

/// A wait names only the handles the kernel made ready.
///
/// A queue that names a handle that is not ready sends the loop to attempt an
/// operation that will only `WouldBlock` again, and — worse — spends the
/// registration, so a future that was in fact making progress is left unwatched.
#[test]
fn test_wait_ready_names_only_the_handles_the_kernel_made_ready() {
    const READY: i64 = 0x4_0001;
    const QUIET: i64 = 0x4_0002;

    fresh_queue();
    let (ready_client, mut ready_peer) = socket_pair();
    let (quiet_client, _quiet_peer) = socket_pair();
    let ready_socket = handle_of(&ready_client);
    let quiet_socket = handle_of(&quiet_client);
    assert_eq!(arm(READY, readable(ready_socket)), Armed::Watching);
    assert_eq!(arm(QUIET, readable(quiet_socket)), Armed::Watching);

    make_readable(&mut ready_peer);
    let named = collect_ready(NEGATIVE_WINDOW);
    assert!(
        named.contains(&READY),
        "the readable handle was not named: {named:?}"
    );
    assert!(
        !named.contains(&QUIET),
        "a handle with nothing on it was named ready: {named:?}"
    );
    assert_eq!(
        named.iter().filter(|key| **key == READY).count(),
        1,
        "one readiness event must be named once: {named:?}"
    );

    disarm(ready_socket);
    disarm(quiet_socket);
    teardown();
}

/// The same handle armed, re-armed and disarmed in a tight loop leaves nothing
/// behind, and each round really unregisters.
///
/// The loop is the point: a skipped delete is invisible in one round and
/// strands a stale key over many. Only a `rearm` tells "dropped" from "still
/// there" — an `arm` on a registered handle succeeds through the re-point.
#[test]
fn test_arm_rearm_disarm_cycle_never_leaves_a_registration_behind() {
    const ROUNDS: i64 = 200;

    fresh_queue();
    let (client, mut peer) = socket_pair();
    let socket = handle_of(&client);

    for round in 0..ROUNDS {
        let key = 0x5_0000 + round;
        assert_eq!(
            arm(key, readable(socket)),
            Armed::Watching,
            "round {round}: a disarmed handle must be registrable again"
        );
        assert!(has_armed(), "round {round}: an armed handle is not counted");
        assert_eq!(
            rearm(key, readable(socket)),
            Armed::Watching,
            "round {round}: the registration must be there to re-point"
        );

        disarm(socket);
        assert!(!has_armed(), "round {round}: the count survived the disarm");
        assert_eq!(
            rearm(key, readable(socket)),
            Armed::Unwatched,
            "round {round}: a disarmed handle was still re-pointable — the delete \
             did not unregister it"
        );
    }

    // The handle itself: with nothing registered on it, a byte on the peer end
    // wakes nobody.
    make_readable(&mut peer);
    let ready = collect_ready(NEGATIVE_WINDOW);
    assert!(
        ready.is_empty(),
        "the last round left a registration behind: {ready:?}"
    );

    teardown();
}

/// An IO future whose handle no queue will accept, and which never completes on
/// its own.
struct Unwatchable;

impl IoPollable for Unwatchable {
    fn interest(&self) -> PollInterest {
        readable(UNACCEPTABLE)
    }

    fn try_complete(&mut self) -> Option<i64> {
        None
    }
}

/// An IO future nothing can report ready is settled, not left pending.
///
/// The assertion is on the task table, which is what the awaiter reads. The
/// raise is read off `Done.exception`, not the thread slot: `settle_value`
/// drains the slot into the entry.
#[test]
fn test_unwatchable_io_future_settles_instead_of_parking_forever() {
    fresh_queue();

    let handle = register_io(Box::new(Unwatchable));

    assert!(
        with_tasks(|tasks| matches!(tasks.get(&handle), Some(TaskEntry::Done { .. })))
            .unwrap_or(false),
        "a future nothing watches was left pending, so no round can ever advance it"
    );
    assert!(
        with_tasks(|tasks| match tasks.get(&handle) {
            Some(TaskEntry::Done { exception, .. }) => exception.is_some(),
            _ => false,
        })
        .unwrap_or(false),
        "the settle must park a raise the awaiter re-stashes at consumption — an \
         entry read as a plain result reports success for an operation no queue \
         ever watched"
    );

    teardown();
}

/// The socket seam's release drops the registration this thread armed.
///
/// `has_armed` is what the driver reads to tell "IO pending" from "nothing to
/// wait on", so a registration left behind after the descriptor is gone parks
/// the loop on a queue naming an fd the process no longer owns — a full park
/// every round, and on a recycled handle another socket's readiness.
#[test]
fn test_release_socket_drops_the_registration_this_thread_armed() {
    const KEY: i64 = 0x6_0001;

    fresh_queue();
    let (client, _peer) = socket_pair();
    let socket = handle_of(&client);
    assert_eq!(arm(KEY, readable(socket)), Armed::Watching);
    assert!(has_armed());

    axle_io_release_socket(socket as i64);
    assert!(
        !has_armed(),
        "a released socket left its registration armed"
    );
    teardown();
}

/// A socket closed on another thread hands the key this thread armed on it
/// back to this thread's next wait — at once, without waiting for a readiness
/// the closed socket may never report — and drops the registration from this
/// queue, which only this thread may do.
///
/// Nothing is written to the peer, so the key can only come back through the
/// abandon: a wait that answered it otherwise would have waited out its whole
/// timeout first.
#[test]
fn test_abandon_from_another_thread_hands_the_key_to_the_arming_wait() {
    const KEY: i64 = 0x6_0002;

    fresh_queue();
    let (client, _peer) = socket_pair();
    let socket = handle_of(&client);
    assert_eq!(arm(KEY, readable(socket)), Armed::Watching);

    let bits = socket as i64;
    std::thread::spawn(move || axle_io_abandon_socket(bits))
        .join()
        .expect("the abandoning thread ends");

    let started = Instant::now();
    let mut ready = Vec::new();
    wait_ready(SETTLE_DEADLINE, &mut ready);
    assert_eq!(ready, vec![KEY], "the abandoned key was not handed back");
    assert!(
        started.elapsed() < SETTLE_DEADLINE,
        "the wait blocked instead of answering the abandoned key"
    );
    assert!(
        !has_armed(),
        "the arming thread kept the registration of a socket it was told is closed"
    );

    // Answered once: the next wait has nothing of the socket's left to name.
    assert!(collect_ready(NEGATIVE_WINDOW).is_empty());
    // The last owner's release, which retires the closed mark before the
    // descriptor's number goes back to the system.
    axle_io_release_socket(bits);
    teardown();
}

/// A close posted before this thread has a mailbox — its first watched arm is
/// what mints one — still reaches the key that arm notes.
///
/// The window is a sibling closing the socket between a future's last look at
/// it and its arm: the post finds no mailbox here, and without the socket's
/// closed mark the key parks on a readiness a closed socket never reports. The
/// wait is given the whole deadline, so only the mark can answer it early.
#[test]
fn test_an_abandon_posted_before_the_first_arm_reaches_the_key() {
    const KEY: i64 = 0x6_0006;

    fresh_queue();
    let (client, _peer) = socket_pair();
    let socket = handle_of(&client);
    let bits = socket as i64;
    std::thread::spawn(move || axle_io_abandon_socket(bits))
        .join()
        .expect("the abandoning thread ends");

    assert_eq!(arm(KEY, readable(socket)), Armed::Watching);
    let started = Instant::now();
    let mut ready = Vec::new();
    wait_ready(SETTLE_DEADLINE, &mut ready);
    assert_eq!(
        ready,
        vec![KEY],
        "a close posted before the arming thread had a mailbox was lost"
    );
    assert!(
        started.elapsed() < SETTLE_DEADLINE,
        "the wait blocked instead of answering the key of a closed socket"
    );
    assert!(
        !has_armed(),
        "the arming thread kept the registration of a socket it was told is closed"
    );

    axle_io_release_socket(bits);
    teardown();
}

/// The last owner's release retires the closed mark with the descriptor: the
/// next socket to take the number is a healthy one, and a thread's first arm
/// on it is not answered as closed.
#[test]
fn test_the_release_retires_the_closed_mark_with_the_descriptor() {
    const FRESH: i64 = 0x6_0007;

    fresh_queue();
    let (client, _peer) = socket_pair();
    let socket = handle_of(&client);
    let bits = socket as i64;
    std::thread::spawn(move || axle_io_abandon_socket(bits))
        .join()
        .expect("the abandoning thread ends");
    axle_io_release_socket(bits);

    // No mailbox yet, so the first arm looks at the marks.
    teardown();
    assert_eq!(arm(FRESH, readable(socket)), Armed::Watching);
    assert!(
        collect_ready(NEGATIVE_WINDOW).is_empty(),
        "a closed mark outlived the release of its descriptor"
    );
    assert!(has_armed());

    disarm(socket);
    teardown();
}

/// A thread that armed nothing on an abandoned socket answers nothing for it.
#[test]
fn test_abandon_of_a_socket_this_thread_never_armed_names_nothing() {
    const KEY: i64 = 0x6_0003;

    fresh_queue();
    let (armed_client, _armed_peer) = socket_pair();
    let (other_client, _other_peer) = socket_pair();
    assert_eq!(
        arm(KEY, readable(handle_of(&armed_client))),
        Armed::Watching
    );

    let other = handle_of(&other_client) as i64;
    axle_io_abandon_socket(other);
    assert!(
        collect_ready(NEGATIVE_WINDOW).is_empty(),
        "a key was answered for a socket it was never armed on"
    );
    assert!(has_armed(), "the unrelated registration was dropped");

    // The abandoned socket's last owner retires its closed mark.
    axle_io_release_socket(other);
    disarm(handle_of(&armed_client));
    teardown();
}

/// A close notice still waiting in this thread's mailbox when the descriptor's
/// last owner releases it does not outlive the descriptor: the number goes back
/// to the operating system, and the next socket to take it is a healthy one.
///
/// The same descriptor stands in for the reused number, since a notice carries
/// the number alone. Without the purge the next wait drops the new
/// registration and answers its key as closed.
#[test]
fn test_a_notice_posted_before_the_last_release_spares_the_next_registration() {
    const RETIRED: i64 = 0x6_0004;
    const FRESH: i64 = 0x6_0005;

    fresh_queue();
    let (client, _peer) = socket_pair();
    let socket = handle_of(&client);
    assert_eq!(arm(RETIRED, readable(socket)), Armed::Watching);

    let bits = socket as i64;
    std::thread::spawn(move || axle_io_abandon_socket(bits))
        .join()
        .expect("the abandoning thread ends");
    axle_io_release_socket(bits);

    assert_eq!(arm(FRESH, readable(socket)), Armed::Watching);
    assert!(
        collect_ready(NEGATIVE_WINDOW).is_empty(),
        "a notice about the released descriptor was read as the close of the next \
         registration on its number"
    );
    assert!(
        has_armed(),
        "the registration that took the number was dropped by a stale notice"
    );

    disarm(socket);
    teardown();
}

/// The two entries the stdlib socket seam declares are the spellings the ABI
/// table names; a rename on either side is a link failure, and this says which
/// side moved.
#[test]
fn test_io_entries_are_the_abi_table_spellings() {
    assert_eq!(
        stringify!(axle_io_release_socket),
        io_symbol::RELEASE_SOCKET
    );
    assert_eq!(
        stringify!(axle_io_abandon_socket),
        io_symbol::ABANDON_SOCKET
    );
}

/// An IO future on `socket` that never completes on its own.
#[cfg(unix)]
struct NeverReady(RawSocketHandle);

#[cfg(unix)]
impl IoPollable for NeverReady {
    fn interest(&self) -> PollInterest {
        readable(self.0)
    }

    fn try_complete(&mut self) -> Option<i64> {
        None
    }
}

/// A future refused a place beside a live waiter settles that waiter too.
///
/// The refusal says the queue lost the descriptor (closed under the
/// registration), so the waiter already on it will never be named either.
///
/// Unix only: epoll and kqueue refuse the re-point on a closed descriptor; the
/// Windows backend keeps its own record and accepts it.
#[cfg(unix)]
#[test]
fn test_a_refused_join_settles_the_waiter_already_on_the_descriptor() {
    fresh_queue();
    let (client, _peer) = socket_pair();
    let socket = handle_of(&client);
    let first = register_io(Box::new(NeverReady(socket)));
    assert!(
        with_tasks(|tasks| matches!(tasks.get(&first), Some(TaskEntry::Io(_)))).unwrap_or(false),
        "the first future must be watched on a live descriptor"
    );

    drop(client);
    let second = register_io(Box::new(NeverReady(socket)));

    for handle in [first, second] {
        assert!(
            with_tasks(|tasks| matches!(
                tasks.get(&handle),
                Some(TaskEntry::Done {
                    exception: Some(_),
                    ..
                })
            ))
            .unwrap_or(false),
            "future {handle} was left pending on a descriptor the queue no longer holds"
        );
    }
    assert!(
        !has_armed(),
        "the count still names a descriptor nothing watches"
    );

    teardown();
}

/// [`NeverReady`] on the write direction: arming it widens the interest.
#[cfg(unix)]
struct NeverReadyWrite(RawSocketHandle);

#[cfg(unix)]
impl IoPollable for NeverReadyWrite {
    fn interest(&self) -> PollInterest {
        PollInterest {
            socket: self.0,
            write: true,
        }
    }

    fn try_complete(&mut self) -> Option<i64> {
        None
    }
}

/// A widening join on a closed descriptor settles the read waiter already on
/// it — the platform path, which the same-direction join below reaches too.
#[cfg(unix)]
#[test]
fn test_a_widening_join_on_a_closed_descriptor_settles_the_waiter_already_on_it() {
    fresh_queue();
    let (client, _peer) = socket_pair();
    let socket = handle_of(&client);
    let reader = register_io(Box::new(NeverReady(socket)));
    assert!(
        with_tasks(|tasks| matches!(tasks.get(&reader), Some(TaskEntry::Io(_)))).unwrap_or(false),
        "the read waiter must be watched on a live descriptor"
    );

    drop(client);
    let writer = register_io(Box::new(NeverReadyWrite(socket)));

    for handle in [reader, writer] {
        assert!(
            with_tasks(|tasks| matches!(
                tasks.get(&handle),
                Some(TaskEntry::Done {
                    exception: Some(_),
                    ..
                })
            ))
            .unwrap_or(false),
            "future {handle} was left pending on a descriptor the queue no longer holds"
        );
    }
    assert!(
        !has_armed(),
        "the count still names a descriptor nothing watches"
    );

    teardown();
}

/// Every waiter on a dropped descriptor is settled, not only the first.
#[cfg(unix)]
#[test]
fn test_a_dropped_descriptor_settles_every_waiter_it_held() {
    fresh_queue();
    let (client, _peer) = socket_pair();
    let socket = handle_of(&client);
    let waiters: Vec<i64> = (0..3)
        .map(|_| register_io(Box::new(NeverReady(socket))))
        .collect();
    for handle in &waiters {
        assert!(
            with_tasks(|tasks| matches!(tasks.get(handle), Some(TaskEntry::Io(_))))
                .unwrap_or(false),
            "waiter {handle} must be watched on a live descriptor"
        );
    }

    drop(client);
    let late = register_io(Box::new(NeverReady(socket)));

    for handle in waiters.iter().copied().chain(std::iter::once(late)) {
        assert!(
            with_tasks(|tasks| matches!(
                tasks.get(&handle),
                Some(TaskEntry::Done {
                    exception: Some(_),
                    ..
                })
            ))
            .unwrap_or(false),
            "future {handle} was left pending on a descriptor the queue no longer holds"
        );
    }
    assert!(
        !has_armed(),
        "the count still names a descriptor nothing watches"
    );

    teardown();
}

/// The control: a second waiter on a **live** descriptor stays parked *and*
/// watched, and readiness still reaches it.
#[cfg(unix)]
#[test]
fn test_a_second_waiter_on_a_live_descriptor_is_joined_and_still_watched() {
    fresh_queue();
    let (client, mut peer) = socket_pair();
    let socket = handle_of(&client);
    let first = register_io(Box::new(NeverReady(socket)));
    let second = register_io(Box::new(NeverReady(socket)));

    for handle in [first, second] {
        assert!(
            with_tasks(|tasks| matches!(tasks.get(&handle), Some(TaskEntry::Io(_))))
                .unwrap_or(false),
            "future {handle} must stay parked on a live descriptor"
        );
    }
    assert!(has_armed(), "the live descriptor must still be armed");

    make_readable(&mut peer);
    assert!(
        !wait_for_readiness(SETTLE_DEADLINE).is_empty(),
        "a joined waiter's descriptor must still report readiness"
    );

    teardown();
}
