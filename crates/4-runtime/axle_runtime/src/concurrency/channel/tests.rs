//! The guard for the claims the kernel channel rests on: a wake that finds an
//! empty queue re-parks the task it woke, the close is end of stream for both
//! halves, a parked send is released by a receive with the value it carried,
//! one release wakes the longest-parked waiter and never a task that stopped
//! waiting, and the non-blocking pair carries the same claims without the wait.
//!
//! Every test drives the carrier with a bounded wait, so a wake that never comes
//! fails the test instead of hanging the run.

use std::time::{Duration, Instant};

use crate::carrier::{axle_task_spawn, run_step};
use crate::channel::{Channel, Received, SendAttempt, SendOutcome, TryReceived};
use crate::coro::consume::{try_consume, Consume};
use crate::coro_scheduler::park_idle;
use crate::thread::with_tasks;

/// What a receive answers a task on a closed, drained channel.
const CLOSED: i64 = -2;

/// How long a test gives a wake to arrive before it calls the wake missing.
/// Generous: it bounds a failure, and never a passing run.
const SETTLE_DEADLINE: Duration = Duration::from_secs(5);

/// Receive one value from the channel its argument points at, answering the
/// value itself or [`CLOSED`].
extern "C" fn receiver(arg: *mut u8) -> i64 {
    // SAFETY: every test spawns this task with the address of a channel it keeps
    // alive for the task's whole life.
    let channel: &Channel = unsafe { &*(arg as *const Channel) };
    match channel.recv() {
        Received::Value(value) => value,
        Received::Closed => CLOSED,
    }
}

/// Spawn `receiver` on `channel`, on this thread's carrier.
fn spawn_receiver(channel: &Channel) -> i64 {
    let arg = channel as *const Channel as *mut u8;
    // SAFETY: `receiver` is this module's entry, and the channel outlives the
    // task because the caller holds it.
    unsafe { axle_task_spawn(receiver, arg) }
}

/// What a sending task is handed: the channel to send on and the value to
/// carry.
struct SendCall {
    channel: *const Channel,
    value: i64,
}

/// Send the value this call names on the channel it names, answering `0` on
/// success or [`CLOSED`].
///
/// A send that parks holds its value in this frame; the wake carries nothing,
/// so the woken task re-tests and queues the value itself.
extern "C" fn sending(arg: *mut u8) -> i64 {
    // SAFETY: every test spawns this task with the address of a `SendCall` it
    // keeps alive for the task's whole life, naming a channel that outlives it
    // too.
    let call = unsafe { &*(arg as *const SendCall) };
    let channel = unsafe { &*call.channel };
    match channel.send(call.value) {
        SendOutcome::Sent => 0,
        SendOutcome::Closed => CLOSED,
    }
}

/// Spawn `sending` with `call`, on this thread's carrier.
fn spawn_sender(call: &SendCall) -> i64 {
    let arg = call as *const SendCall as *mut u8;
    // SAFETY: `sending` is this module's entry, and the caller keeps `call` —
    // and the channel it names — alive for the task's whole life.
    unsafe { axle_task_spawn(sending, arg) }
}

/// Drive this thread's carrier until `handle` settles, or `within` elapses;
/// `None` when the deadline passes first.
///
/// A bounded drive rather than `axle_await`: a wake that never comes must fail
/// the test, and an unbounded await would hang the run instead.
fn drive_until_settled(handle: i64, within: Duration) -> Option<i64> {
    let start = Instant::now();
    loop {
        match try_consume(handle) {
            Consume::Value(value) => return Some(value),
            Consume::Pending => {}
            Consume::Missing | Consume::WrongVerb | Consume::OwnHandle => return None,
        }
        if start.elapsed() >= within {
            return None;
        }
        if !run_step() {
            park_idle();
        }
    }
}

/// Run the carrier until nothing is runnable, so every spawned task has reached
/// its park.
fn run_until_quiet() {
    while run_step() {}
}

/// A wake that finds the queue empty re-parks the task it woke, and a task
/// parked on a channel waits on no queue of the table's.
///
/// Red if the empty arm settles the receive instead of parking, and red on the
/// queue assertion if parking re-queues the task rather than filing it for the
/// primitive to wake.
#[test]
fn test_a_wake_that_finds_the_queue_empty_reparks_without_consuming() {
    let channel = Box::new(Channel::unbounded());
    let handle = spawn_receiver(&channel);
    assert!(
        run_step(),
        "the receiver runs and parks on the empty channel"
    );
    assert!(
        with_tasks(|t| t.take_stackful())
            .expect("a live thread always has a task table")
            .is_none(),
        "a task parked on a channel waits on the channel, not on the carrier's queue"
    );

    // A wake with nothing behind it: the one a receiving task has to survive.
    crate::thread::wake_task_homed(handle, &crate::inbox::current_inbox());
    assert!(run_step(), "the woken receiver resumes");
    assert!(
        matches!(try_consume(handle), Consume::Pending),
        "a wake that found the queue empty settled the receive instead of re-parking it"
    );
    assert_eq!(
        channel.recv_waiter_count(),
        1,
        "the re-parked receive is registered once, not once per wake"
    );

    assert_eq!(channel.try_send(5), SendAttempt::Sent);
    assert_eq!(
        drive_until_settled(handle, SETTLE_DEADLINE),
        Some(5),
        "the value sent after the empty wake reaches the parked receive"
    );
    assert_eq!(
        channel.recv_waiter_count(),
        0,
        "a receive that got its value is no longer a waiter"
    );
}

/// The close is end of stream for a parked receive.
///
/// Red if the close stops waking: the receive then parks on a value nothing can
/// send, and the bounded drive reports it.
#[test]
fn test_close_wakes_a_parked_receive_with_end_of_stream() {
    let channel = Box::new(Channel::unbounded());
    let handle = spawn_receiver(&channel);
    assert!(run_step(), "the receiver runs and parks");
    channel.close();
    assert_eq!(
        drive_until_settled(handle, SETTLE_DEADLINE),
        Some(CLOSED),
        "a receive on a closed channel must answer end of stream"
    );
}

/// Values sent before the close are still delivered after it; only a drained
/// closed channel is end of stream.
#[test]
fn test_values_sent_before_the_close_are_delivered_after_it() {
    let channel = Channel::unbounded();
    assert_eq!(channel.try_send(1), SendAttempt::Sent);
    assert_eq!(channel.try_send(2), SendAttempt::Sent);
    channel.close();
    assert_eq!(channel.recv(), Received::Value(1));
    assert_eq!(channel.try_recv(), TryReceived::Value(2));
    assert_eq!(channel.recv(), Received::Closed);
    assert_eq!(channel.try_recv(), TryReceived::Closed);
}

/// A second close changes nothing — the handle's own teardown reaches the door
/// after the user's.
#[test]
fn test_a_second_close_is_a_no_op() {
    let channel = Channel::unbounded();
    channel.close();
    channel.close();
    assert_eq!(channel.try_send(1), SendAttempt::Closed);
    assert_eq!(channel.try_recv(), TryReceived::Closed);
}

/// A receive releases the task parked in a send, and the value that task
/// carried arrives.
///
/// Red if the pop forgets to wake a send waiter, and separately red if the
/// woken send returns without pushing: the receiver spawned after it then finds
/// an empty queue and the drive times out.
#[test]
fn test_a_receive_releases_a_task_parked_in_send_and_its_value_arrives() {
    let channel = Box::new(Channel::bounded(1));
    let call = Box::new(SendCall {
        channel: &*channel as *const Channel,
        value: 7,
    });
    assert_eq!(channel.try_send(1), SendAttempt::Sent, "the one slot");

    let handle = spawn_sender(&call);
    assert!(run_step(), "the sender runs and parks on the full channel");
    assert_eq!(channel.send_waiter_count(), 1);

    assert_eq!(
        channel.recv(),
        Received::Value(1),
        "the receive frees the slot"
    );
    assert_eq!(
        drive_until_settled(handle, SETTLE_DEADLINE),
        Some(0),
        "the receive never released the task parked in send"
    );
    assert_eq!(
        channel.send_waiter_count(),
        0,
        "the released send left the list"
    );

    let reader = spawn_receiver(&channel);
    assert_eq!(
        drive_until_settled(reader, SETTLE_DEADLINE),
        Some(7),
        "the woken send never queued the value it carried"
    );
}

/// Two sends parked on a full channel are released in the order they parked,
/// one per slot a receive frees — the second is neither lost nor woken early.
///
/// Red under a LIFO release, or a stale handle left by a finished send: either
/// leaves a sender parked on a channel with room.
#[test]
fn test_parked_sends_are_released_in_order_one_per_freed_slot() {
    let channel = Box::new(Channel::bounded(1));
    assert_eq!(channel.try_send(0), SendAttempt::Sent);
    let first = Box::new(SendCall {
        channel: &*channel as *const Channel,
        value: 1,
    });
    let second = Box::new(SendCall {
        channel: &*channel as *const Channel,
        value: 2,
    });
    let first_handle = spawn_sender(&first);
    let second_handle = spawn_sender(&second);
    run_until_quiet();
    assert_eq!(channel.send_waiter_count(), 2, "both sends are parked");

    assert_eq!(channel.try_recv(), TryReceived::Value(0));
    assert_eq!(
        drive_until_settled(first_handle, SETTLE_DEADLINE),
        Some(0),
        "the first send to park is the first released"
    );
    assert!(
        matches!(try_consume(second_handle), Consume::Pending),
        "one freed slot releases one send, not both"
    );
    assert_eq!(channel.try_recv(), TryReceived::Value(1));
    assert_eq!(
        drive_until_settled(second_handle, SETTLE_DEADLINE),
        Some(0),
        "the second send is released by the second freed slot"
    );
    assert_eq!(channel.try_recv(), TryReceived::Value(2));
    assert_eq!(channel.send_waiter_count(), 0);
}

/// One value wakes one parked receive — the longest-waiting — and the other
/// stays parked until a value of its own arrives.
#[test]
fn test_one_send_wakes_the_longest_parked_receive_only() {
    let channel = Box::new(Channel::unbounded());
    let first = spawn_receiver(&channel);
    let second = spawn_receiver(&channel);
    run_until_quiet();
    assert_eq!(channel.recv_waiter_count(), 2);

    assert_eq!(channel.try_send(10), SendAttempt::Sent);
    assert_eq!(drive_until_settled(first, SETTLE_DEADLINE), Some(10));
    assert!(
        matches!(try_consume(second), Consume::Pending),
        "a second receive was woken by a value that was not its"
    );
    assert_eq!(channel.recv_waiter_count(), 1);
    assert_eq!(channel.try_send(20), SendAttempt::Sent);
    assert_eq!(drive_until_settled(second, SETTLE_DEADLINE), Some(20));
}

/// A value taken by a caller that never parked leaves the woken receive to
/// register again rather than to answer — and the next value still reaches it.
#[test]
fn test_a_receive_woken_for_a_value_another_caller_took_reparks() {
    let channel = Box::new(Channel::unbounded());
    let handle = spawn_receiver(&channel);
    assert!(run_step(), "the receiver parks");
    assert_eq!(channel.try_send(1), SendAttempt::Sent);
    // The frame takes the value before the woken task runs.
    assert_eq!(channel.try_recv(), TryReceived::Value(1));
    let _ = run_step();
    assert!(matches!(try_consume(handle), Consume::Pending));
    assert_eq!(channel.recv_waiter_count(), 1, "registered again, once");
    assert_eq!(channel.try_send(2), SendAttempt::Sent);
    assert_eq!(drive_until_settled(handle, SETTLE_DEADLINE), Some(2));
}

/// A full bounded channel refuses a non-blocking send with *full*, never
/// *closed* — the two are opposite advice to the caller.
#[test]
fn test_try_send_at_capacity_reports_full_not_closed() {
    let channel = Channel::bounded(1);
    assert_eq!(channel.try_send(1), SendAttempt::Sent);
    assert_eq!(
        channel.try_send(2),
        SendAttempt::Full(2),
        "a full open channel is Full, never Closed"
    );
}

/// A capacity of zero is served as one.
#[test]
fn test_zero_capacity_is_served_as_one() {
    let channel = Channel::bounded(0);
    assert_eq!(channel.try_send(1), SendAttempt::Sent);
    assert_eq!(
        channel.try_send(2),
        SendAttempt::Full(2),
        "the one value it took is the whole of its capacity"
    );
}

/// Close releases a task parked in a send, whose queue is full and which would
/// otherwise wait for room nothing will make.
#[test]
fn test_close_releases_a_task_parked_in_send() {
    let channel = Box::new(Channel::bounded(1));
    let call = Box::new(SendCall {
        channel: &*channel as *const Channel,
        value: 7,
    });
    assert_eq!(channel.try_send(1), SendAttempt::Sent);
    let handle = spawn_sender(&call);
    assert!(run_step(), "the sender runs and parks on the full channel");
    channel.close();
    assert_eq!(
        drive_until_settled(handle, SETTLE_DEADLINE),
        Some(CLOSED),
        "close must release a send parked on space that can never be made"
    );
}

/// A send after close is refused, blocking or not.
#[test]
fn test_send_after_close_is_refused() {
    let channel = Channel::unbounded();
    channel.close();
    assert_eq!(channel.try_send(1), SendAttempt::Closed);
    assert_eq!(channel.send(2), SendOutcome::Closed);
}

/// A non-blocking receive tells an empty channel from a closed one.
#[test]
fn test_try_recv_distinguishes_empty_from_closed() {
    let channel = Channel::unbounded();
    assert_eq!(channel.try_recv(), TryReceived::Empty);
    assert_eq!(channel.try_send(5), SendAttempt::Sent);
    assert_eq!(channel.try_recv(), TryReceived::Value(5));
    channel.close();
    assert_eq!(channel.try_recv(), TryReceived::Closed);
}

/// A non-blocking receive frees a slot, so it releases a task parked in a send
/// exactly as a waiting receive does.
#[test]
fn test_try_recv_releases_a_task_parked_in_send() {
    let channel = Box::new(Channel::bounded(1));
    let call = Box::new(SendCall {
        channel: &*channel as *const Channel,
        value: 7,
    });
    assert_eq!(channel.try_send(1), SendAttempt::Sent);
    let handle = spawn_sender(&call);
    assert!(run_step(), "the sender runs and parks on the full channel");
    assert_eq!(channel.try_recv(), TryReceived::Value(1));
    assert_eq!(
        drive_until_settled(handle, SETTLE_DEADLINE),
        Some(0),
        "a non-blocking receive never released the task parked in send"
    );
    let reader = spawn_receiver(&channel);
    assert_eq!(drive_until_settled(reader, SETTLE_DEADLINE), Some(7));
}

/// A plain frame's receive drives its own carrier: the task that will send runs
/// on this very thread, so a receive that blocked the thread would never see
/// the value.
#[test]
fn test_a_frames_receive_drives_the_task_that_sends() {
    static CHANNEL: Channel = Channel::unbounded();
    extern "C" fn sends_later(_arg: *mut u8) -> i64 {
        match CHANNEL.send(99) {
            SendOutcome::Sent => 0,
            SendOutcome::Closed => CLOSED,
        }
    }
    let handle = unsafe { axle_task_spawn(sends_later, core::ptr::null_mut()) };
    assert_eq!(CHANNEL.recv(), Received::Value(99));
    assert_eq!(drive_until_settled(handle, SETTLE_DEADLINE), Some(0));
}
