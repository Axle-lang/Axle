//! Channels a task waits on — `UnboundedChannel` and `BoundedChannel`, both
//! carried by the kernel channel of [`axle_runtime::channel`] and monomorphised
//! to an `i32` payload at the FFI boundary, since Axle's `Channel` trait is
//! typed `i32` in the `.axle` file. Broader element types need generic
//! monomorphisation for stdlib symbols.
//!
//! The wait is the kernel's, and it is not the wait of a thread: `send` and
//! `receive` suspend the **task** that makes them and hand its carrier back to
//! the loop, so either can be reached from the body of a `spawn`ed task without
//! freezing every other task that carrier runs. A frame with no task on it —
//! `main`, or a native that made its own thread — drives that loop instead,
//! which is the answer `await` gives from the same frame.
//!
//! # Entry / exit invariants
//!
//! Entry: a live handle registered by `new` for the type named, and a payload
//! already converted to `i32`.
//!
//! Exit: a waiting verb answers a value or an `Err` the shim raises, never a
//! panic; the non-waiting pair answers the sentinel the `.axle` surface gives
//! it — `false` for [`ConcurrentChannel::try_send`], `0` for
//! [`ConcurrentChannel::try_receive`].

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::Arc;

use axle_common::lang::exception_name;

use axle_runtime::channel::{Channel, Received, SendAttempt, SendOutcome, TryReceived};
use axle_runtime::coro;
use axle_runtime::marshal::AxleException;
use axle_runtime::wait::Poll;
use axle_stdlib_macros::axle_native;

use super::waiting;
use crate::native::class_names::CHANNEL;
use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;

/// The message a closed channel answers every send and receive with.
const CHANNEL_CLOSED: &str = "channel closed";

/// A thin shell over the kernel's [`Channel`], whose registry slot the compiler
/// releases once at the owning scope exit.
///
/// The kernel is shared: a task parked in `send` or `receive` holds its own
/// [`Arc`] of it for the wait. When the owner's scope ends with a task still
/// parked, the release **closes** the kernel, waking that task into end of
/// stream rather than leaving it parked on memory that is gone. A second
/// `close` is a no-op.
pub struct ConcurrentChannel {
    kernel: Arc<Channel>,
}

impl Drop for ConcurrentChannel {
    fn drop(&mut self) {
        self.kernel.close();
    }
}

impl ConcurrentChannel {
    /// A channel with no capacity bound.
    pub fn unbounded() -> Self {
        Self {
            kernel: Arc::new(Channel::unbounded()),
        }
    }

    /// A channel holding `capacity` values before a send must wait for one to be
    /// taken.
    ///
    /// A capacity below one is read as one: a channel that buffers nothing
    /// would need a sender and a receiver to meet inside one call, and this
    /// channel hands off through a queue.
    pub fn bounded(capacity: i32) -> Self {
        let slots = usize::try_from(capacity.max(1)).unwrap_or(1);
        Self {
            kernel: Arc::new(Channel::bounded(slots)),
        }
    }

    /// Enqueue `value`, waiting while the channel is full.
    ///
    /// The wait parks a task and drives the loop otherwise — the module header.
    /// A closed channel is an answer rather than a wait, and does not queue the
    /// value.
    #[cfg(test)]
    pub fn send(&self, value: i32) -> AxleResult<()> {
        send_on(&self.kernel, value)
    }

    /// Dequeue the next value, waiting until one is available.
    ///
    /// End of stream is the error rather than a sentinel value: the `.axle`
    /// surface types this `! InterruptedException`, and a caller that reads a
    /// sentinel as a payload has no way to tell a closed channel from a `0`
    /// somebody sent.
    #[cfg(test)]
    pub fn receive(&self) -> AxleResult<i32> {
        receive_on(&self.kernel)
    }

    /// The kernel, shared — what a waiting shim holds across its park.
    fn kernel(&self) -> Arc<Channel> {
        Arc::clone(&self.kernel)
    }

    /// Enqueue `value` if it fits right now; `false` when the channel is full or
    /// closed.
    pub fn try_send(&self, value: i32) -> bool {
        matches!(self.kernel.try_send(i64::from(value)), SendAttempt::Sent)
    }

    /// Take the next value if one is ready, and `0` otherwise.
    ///
    /// Empty and closed collapse here because the surface has one `i32` to
    /// spell both with: a caller that needs the distinction asks
    /// [`ConcurrentChannel::receive`].
    pub fn try_receive(&self) -> i32 {
        match self.kernel.try_recv() {
            TryReceived::Value(value) => value as i32,
            TryReceived::Empty | TryReceived::Closed => 0,
        }
    }

    /// Drop the sending half, which is the end-of-stream a parked receive waits
    /// for.
    pub fn close(&self) {
        self.kernel.close();
    }
}

/// Send on a kernel the caller holds a share of.
fn send_on(kernel: &Channel, value: i32) -> AxleResult<()> {
    match kernel.send(i64::from(value)) {
        SendOutcome::Sent => Ok(()),
        SendOutcome::Closed => Err(AxleError::Threading(CHANNEL_CLOSED.to_string())),
    }
}

/// Receive on a kernel the caller holds a share of.
fn receive_on(kernel: &Channel) -> AxleResult<i32> {
    match kernel.recv() {
        // Lossless: every value on this queue entered as an `i32` widened at
        // a send, and nothing else can put one there.
        Received::Value(value) => Ok(value as i32),
        Received::Closed => Err(AxleError::Threading(CHANNEL_CLOSED.to_string())),
    }
}

// ============================================================================
// FFI — shared helpers
// ============================================================================
//
// The two waiting shims first try to answer on a borrow of the handle, which
// takes no share; one that has to wait takes a share of the kernel and waits on
// that, never on a borrow: the wait may park, and the owner's scope may release
// the handle while it does. A null handle is raised as the
// `InterruptedException` both verbs declare.

fn channel_send(handle: i64, value: i32, _err: *mut AxleException) {
    let attempt = handles::with::<ConcurrentChannel, SendAttempt>(handle, |c| {
        c.kernel.try_send(i64::from(value))
    });
    match attempt {
        Some(SendAttempt::Sent) => {}
        Some(SendAttempt::Closed) => raise_on_error(closed::<()>(), ()),
        Some(SendAttempt::Full(_)) | None => {
            if let Some(kernel) = shared_kernel(handle) {
                raise_on_error(send_on(&kernel, value), ());
            }
        }
    }
}

fn channel_receive(handle: i64, _err: *mut AxleException) -> i32 {
    let taken = handles::with::<ConcurrentChannel, TryReceived>(handle, |c| c.kernel.try_recv());
    match taken {
        // Lossless for the reason `receive_on` gives.
        Some(TryReceived::Value(value)) => value as i32,
        Some(TryReceived::Closed) => raise_on_error(closed(), 0),
        Some(TryReceived::Empty) | None => {
            shared_kernel(handle).map_or(0, |kernel| raise_on_error(receive_on(&kernel), 0))
        }
    }
}

/// A send a machine awaits, on a share of the channel: the machine's first look
/// queues the value when there is room.
fn channel_poll_send(handle: i64, value: i32) -> i64 {
    let Some(kernel) = shared_kernel(handle) else {
        return coro::register_ready(waiting::VOID);
    };
    coro::register_wait(move || match kernel.poll_send(i64::from(value)) {
        Poll::Pending => None,
        Poll::Ready(SendOutcome::Sent) => Some(waiting::VOID),
        Poll::Ready(SendOutcome::Closed) => {
            raise_on_error(closed::<()>(), ());
            Some(waiting::VOID)
        }
    })
}

/// A receive a machine awaits, on the same terms.
fn channel_poll_receive(handle: i64) -> i64 {
    let Some(kernel) = shared_kernel(handle) else {
        return coro::register_ready(NO_VALUE);
    };
    coro::register_wait(move || match kernel.poll_recv() {
        Poll::Pending => None,
        Poll::Ready(Received::Value(value)) => Some(value),
        Poll::Ready(Received::Closed) => Some(raise_on_error(closed(), NO_VALUE)),
    })
}

/// What a receive that raised settles with; the exception is the answer.
const NO_VALUE: i64 = 0;

/// The answer a closed channel gives every waiting verb.
fn closed<T>() -> AxleResult<T> {
    Err(AxleError::Threading(CHANNEL_CLOSED.to_string()))
}

/// A share of the kernel behind `handle`, or `None` with the null handle
/// raised.
fn shared_kernel(handle: i64) -> Option<Arc<Channel>> {
    let kernel =
        handles::with::<ConcurrentChannel, Arc<Channel>>(handle, ConcurrentChannel::kernel);
    if kernel.is_none() {
        waiting::raise_null_handle_as_interrupted(CHANNEL);
    }
    kernel
}

/// The value of `result`, or `default` with the error raised as an
/// `InterruptedException` — the error channel `send` and `receive` declare,
/// and the one `std/concurrent` documents a closed channel arriving on. A class
/// the declaration does not name reaches no `catch` written against it.
fn raise_on_error<T>(result: AxleResult<T>, default: T) -> T {
    match result {
        Ok(value) => value,
        Err(e) => {
            AxleException::raise(exception_name::INTERRUPTED, &e.to_string());
            default
        }
    }
}

fn channel_try_send(handle: i64, value: i32) -> bool {
    handles::with_or_default::<ConcurrentChannel, bool>(handle, false, |c| c.try_send(value))
}

fn channel_try_receive(handle: i64) -> i32 {
    handles::with_or_default::<ConcurrentChannel, i32>(handle, 0, |c| c.try_receive())
}

fn channel_close(handle: i64) {
    handles::with::<ConcurrentChannel, ()>(handle, ConcurrentChannel::close);
}

fn channel_release(handle: i64) {
    handles::release::<ConcurrentChannel>(handle);
}

// ============================================================================
// FFI — UnboundedChannel
// ============================================================================

#[axle_native]
fn __axle_stdlib_concurrent_UnboundedChannel_new() -> i64 {
    handles::register(ConcurrentChannel::unbounded())
}

#[axle_native]
fn __axle_stdlib_concurrent_UnboundedChannel_send(
    handle: i64,
    value: i32,
    err: *mut AxleException,
) {
    channel_send(handle, value, err);
}

#[axle_native]
fn __axle_stdlib_concurrent_UnboundedChannel_receive(handle: i64, err: *mut AxleException) -> i32 {
    channel_receive(handle, err)
}

/// `receive`'s suspend form, awaited by a machine in its place.
#[axle_native]
fn __axle_stdlib_concurrent_UnboundedChannel___pollReceive(
    handle: i64,
    _err: *mut AxleException,
) -> i64 {
    channel_poll_receive(handle)
}

#[axle_native]
fn __axle_stdlib_concurrent_UnboundedChannel_trySend(handle: i64, value: i32) -> bool {
    channel_try_send(handle, value)
}

#[axle_native]
fn __axle_stdlib_concurrent_UnboundedChannel_tryReceive(handle: i64) -> i32 {
    channel_try_receive(handle)
}

#[axle_native]
fn __axle_stdlib_concurrent_UnboundedChannel_close(handle: i64) {
    channel_close(handle);
}

#[axle_native]
fn __axle_stdlib_concurrent_UnboundedChannel___release(handle: i64) {
    channel_release(handle);
}

// ============================================================================
// FFI — BoundedChannel
// ============================================================================

#[axle_native]
fn __axle_stdlib_concurrent_BoundedChannel_new(capacity: i32) -> i64 {
    handles::register(ConcurrentChannel::bounded(capacity))
}

#[axle_native]
fn __axle_stdlib_concurrent_BoundedChannel_send(handle: i64, value: i32, err: *mut AxleException) {
    channel_send(handle, value, err);
}

/// `send`'s suspend form, awaited by a machine in its place.
#[axle_native]
fn __axle_stdlib_concurrent_BoundedChannel___pollSend(
    handle: i64,
    value: i32,
    _err: *mut AxleException,
) -> i64 {
    channel_poll_send(handle, value)
}

#[axle_native]
fn __axle_stdlib_concurrent_BoundedChannel_receive(handle: i64, err: *mut AxleException) -> i32 {
    channel_receive(handle, err)
}

/// `receive`'s suspend form, awaited by a machine in its place.
#[axle_native]
fn __axle_stdlib_concurrent_BoundedChannel___pollReceive(
    handle: i64,
    _err: *mut AxleException,
) -> i64 {
    channel_poll_receive(handle)
}

#[axle_native]
fn __axle_stdlib_concurrent_BoundedChannel_trySend(handle: i64, value: i32) -> bool {
    channel_try_send(handle, value)
}

#[axle_native]
fn __axle_stdlib_concurrent_BoundedChannel_tryReceive(handle: i64) -> i32 {
    channel_try_receive(handle)
}

#[axle_native]
fn __axle_stdlib_concurrent_BoundedChannel_close(handle: i64) {
    channel_close(handle);
}

#[axle_native]
fn __axle_stdlib_concurrent_BoundedChannel___release(handle: i64) {
    channel_release(handle);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What this shell adds to the kernel — the `i32` conversion and the error
    /// mapping. Parking is the scheduler's question, and the kernel's own tests
    /// own it (`axle_runtime::channel::tests`).
    #[test]
    fn test_channel_send_receive_round_trips_the_payload() {
        let channel = ConcurrentChannel::unbounded();
        channel.send(42).expect("an open unbounded channel accepts");
        assert_eq!(
            channel.receive().expect("the value just sent is waiting"),
            42
        );
    }

    #[test]
    fn test_receive_on_a_closed_channel_is_an_error() {
        let channel = ConcurrentChannel::unbounded();
        channel.close();
        assert!(
            channel.receive().is_err(),
            "end of stream is an error, not a payload"
        );
    }

    #[test]
    fn test_try_send_at_capacity_is_refused_and_the_values_stay_ordered() {
        let channel = ConcurrentChannel::bounded(2);
        assert!(channel.try_send(10), "the capacity holds two");
        assert!(channel.try_send(20));
        assert!(!channel.try_send(30), "a full channel refuses");
        assert_eq!(channel.try_receive(), 10);
        assert_eq!(channel.try_receive(), 20);
        assert_eq!(channel.try_receive(), 0, "nothing left to take");
    }

    #[test]
    fn test_a_capacity_below_one_is_served_as_one() {
        let channel = ConcurrentChannel::bounded(0);
        assert!(channel.try_send(1), "the one slot a zero capacity buys");
        assert!(!channel.try_send(2), "and that is the whole of it");
    }

    #[test]
    fn test_close_refuses_every_later_send() {
        let channel = ConcurrentChannel::unbounded();
        channel.close();
        assert!(!channel.try_send(1), "a closed channel has no room");
        assert!(
            channel.send(2).is_err(),
            "and the blocking verb answers instead of waiting for room nothing can make"
        );
        channel.close();
    }

    /// A receive on a closed channel raises the class the surface declares,
    /// so a `catch e : InterruptedException` around it is reached.
    #[test]
    fn test_receive_on_a_closed_channel_raises_the_declared_class() {
        let handle = __axle_stdlib_concurrent_UnboundedChannel_new();
        __axle_stdlib_concurrent_UnboundedChannel_close(handle);
        AxleException::reset_last_raised();
        __axle_stdlib_concurrent_UnboundedChannel_receive(handle, core::ptr::null_mut());
        let raised = AxleException::last_raised().map(|(class, _)| class);
        AxleException::reset_last_raised();
        // SAFETY: the take hands this thread's armed exception (or null) to
        // this frame, its one owner, and the free releases it once.
        unsafe {
            axle_runtime::exception::axle_exception_free(
                axle_runtime::exception::axle_take_exception(),
            )
        };
        assert_eq!(raised.as_deref(), Some(exception_name::INTERRUPTED));
        __axle_stdlib_concurrent_UnboundedChannel___release(handle);
    }

    /// A null handle reaches `send` and `receive` as the class they declare.
    #[test]
    fn test_null_handle_raises_the_declared_class() {
        fn raised_class() -> Option<String> {
            let class = AxleException::last_raised().map(|(class, _)| class);
            AxleException::reset_last_raised();
            // SAFETY: the take hands this thread's armed exception (or null)
            // to this frame, its one owner, and the free releases it once.
            unsafe {
                axle_runtime::exception::axle_exception_free(
                    axle_runtime::exception::axle_take_exception(),
                )
            };
            class
        }

        AxleException::reset_last_raised();
        __axle_stdlib_concurrent_BoundedChannel_send(0, 1, core::ptr::null_mut());
        assert_eq!(raised_class().as_deref(), Some(exception_name::INTERRUPTED));
        __axle_stdlib_concurrent_BoundedChannel_receive(0, core::ptr::null_mut());
        assert_eq!(raised_class().as_deref(), Some(exception_name::INTERRUPTED));
    }

    /// A value already queued is taken on the borrow, and a closed channel
    /// still answers end of stream after the queue drains.
    #[test]
    fn test_receive_takes_a_queued_value_then_raises_at_end_of_stream() {
        let handle = __axle_stdlib_concurrent_UnboundedChannel_new();
        AxleException::reset_last_raised();
        __axle_stdlib_concurrent_UnboundedChannel_send(handle, 7, core::ptr::null_mut());
        __axle_stdlib_concurrent_UnboundedChannel_close(handle);
        assert_eq!(
            __axle_stdlib_concurrent_UnboundedChannel_receive(handle, core::ptr::null_mut()),
            7,
            "a value sent before the close is delivered"
        );
        assert!(AxleException::last_raised().is_none());
        __axle_stdlib_concurrent_UnboundedChannel_receive(handle, core::ptr::null_mut());
        let raised = AxleException::last_raised().map(|(class, _)| class);
        AxleException::reset_last_raised();
        // SAFETY: as in the test above.
        unsafe {
            axle_runtime::exception::axle_exception_free(
                axle_runtime::exception::axle_take_exception(),
            )
        };
        assert_eq!(raised.as_deref(), Some(exception_name::INTERRUPTED));
        __axle_stdlib_concurrent_UnboundedChannel___release(handle);
    }

    /// A negative capacity buys the same one slot a zero capacity does.
    #[test]
    fn test_a_negative_capacity_is_served_as_one() {
        let channel = ConcurrentChannel::bounded(-3);
        assert!(channel.try_send(1));
        assert!(!channel.try_send(2));
    }

    /// The owner's release closes the kernel a waiting shim still holds a
    /// share of, so a task parked on the channel wakes into end of stream
    /// instead of staying parked on a channel nobody can reach.
    #[test]
    fn test_release_closes_the_kernel_a_waiting_share_holds() {
        let handle = __axle_stdlib_concurrent_UnboundedChannel_new();
        let kernel = shared_kernel(handle).expect("a live handle yields its kernel");
        __axle_stdlib_concurrent_UnboundedChannel___release(handle);
        assert_eq!(
            kernel.try_recv(),
            TryReceived::Closed,
            "the release left the shared kernel open"
        );
        assert_eq!(kernel.try_send(1), SendAttempt::Closed);
    }
}
