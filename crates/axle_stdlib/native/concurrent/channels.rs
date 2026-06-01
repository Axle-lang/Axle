//! Cross-thread message channels — `UnboundedChannel`,
//! `BoundedChannel`, monomorphised to `i32` payload at the FFI
//! boundary because Axle's `Channel` interface is typed `i32` in
//! the `.axle` file. Broader element types need generic
//! monomorphisation for stdlib symbols.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_runtime::marshal::AxleException;
use axle_stdlib_macros::axle_native;
use crossbeam_channel::{bounded, unbounded, Receiver, Sender};

use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;

/// Unbounded MPMC channel
pub struct Channel<T> {
    sender: Sender<T>,
    receiver: Receiver<T>,
}

impl<T: Send + 'static> Channel<T> {
    /// Create an unbounded channel
    pub fn unbounded() -> Self {
        let (sender, receiver) = unbounded();
        Self { sender, receiver }
    }

    /// Create a bounded channel with capacity
    pub fn bounded(capacity: usize) -> Self {
        let (sender, receiver) = bounded(capacity);
        Self { sender, receiver }
    }

    /// Send a message (blocking if full)
    pub fn send(&self, value: T) -> AxleResult<()> {
        self.sender
            .send(value)
            .map_err(|e| AxleError::Threading(e.to_string()))
    }

    /// Receive a message (blocking if empty)
    pub fn receive(&self) -> AxleResult<Option<T>> {
        match self.receiver.recv() {
            Ok(val) => Ok(Some(val)),
            Err(_) => Ok(None),
        }
    }

    /// Try send without blocking
    pub fn try_send(&self, value: T) -> bool {
        self.sender.try_send(value).is_ok()
    }

    /// Try receive without blocking
    pub fn try_receive(&self) -> Option<T> {
        self.receiver.try_recv().ok()
    }

    /// Clone sender for multiple producers
    pub fn sender(&self) -> Sender<T> {
        self.sender.clone()
    }

    /// Clone receiver for consumption
    pub fn receiver(&self) -> Receiver<T> {
        self.receiver.clone()
    }
}

type ConcurrentChannel = Channel<i32>;

// ============================================================================
// FFI — shared helpers
// ============================================================================

fn channel_send(handle: i64, value: i32, _err: *mut AxleException) {
    handles::with_or_raise::<ConcurrentChannel, _, _>(
        handle,
        handles::HandleRaise::io("Channel"),
        (),
        |c| c.send(value),
    );
}

fn channel_receive(handle: i64, _err: *mut AxleException) -> i32 {
    handles::with_or_raise::<ConcurrentChannel, _, _>(
        handle,
        handles::HandleRaise::io("Channel"),
        0,
        |c| match c.receive() {
            // `c.receive()` returns Ok(None) on a closed channel —
            // surface as a domain-specific io_exception via Err so
            // the with_or_raise wrapper raises it.
            Ok(Some(v)) => Ok(v),
            Ok(None) => Err(AxleError::Threading("channel closed".to_string())),
            Err(e) => Err(e),
        },
    )
}

fn channel_try_send(handle: i64, value: i32) -> bool {
    handles::with_or_default::<ConcurrentChannel, bool>(handle, false, |c| c.try_send(value))
}

fn channel_try_receive(handle: i64) -> i32 {
    handles::with::<ConcurrentChannel, Option<i32>>(handle, |c| c.try_receive())
        .flatten()
        .unwrap_or(0)
}

fn channel_close(handle: i64) {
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

#[axle_native]
fn __axle_stdlib_concurrent_UnboundedChannel_trySend(handle: i64, value: i32) -> bool {
    // Unbounded channels never block on send — succeed unless
    // the handle is invalid or the channel is closed (the
    // underlying crossbeam sender returns Err on closed).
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

// ============================================================================
// FFI — BoundedChannel
// ============================================================================

#[axle_native]
fn __axle_stdlib_concurrent_BoundedChannel_new(capacity: i32) -> i64 {
    handles::register(ConcurrentChannel::bounded(capacity.max(0) as usize))
}

#[axle_native]
fn __axle_stdlib_concurrent_BoundedChannel_send(handle: i64, value: i32, err: *mut AxleException) {
    channel_send(handle, value, err);
}

#[axle_native]
fn __axle_stdlib_concurrent_BoundedChannel_receive(handle: i64, err: *mut AxleException) -> i32 {
    channel_receive(handle, err)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_channel_send_receive() {
        let channel: Channel<i32> = Channel::unbounded();
        channel.send(42).unwrap();
        let msg = channel.receive().unwrap();
        assert_eq!(msg, Some(42));
    }
}
