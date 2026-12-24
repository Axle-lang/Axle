//! Handing the stdlib's blocking calls off the carrier.
//!
//! A synchronous call on a blocking descriptor parks the calling thread in the
//! kernel — an `accept` with no peer, a `recv` with nothing arrived, a child
//! process that has not exited — and on a **carrier** that thread runs several
//! tasks, so a call made in place starves every sibling until the kernel
//! answers. It is handed to the runtime's worker pool, the submitting task
//! parks, and the carrier keeps running what it holds.
//!
//! The callers: `Socket`'s connect, `ServerSocket::accept`,
//! `SocketInputStream::read_into`, `SocketOutputStream::write_data`, every name
//! lookup and reachability probe (`dns.rs`, `inet.rs`), and `Process.waitFor`.
//!
//! A native a machine may call too states its call once, as a [`BlockingCall`]:
//! the blocking verb waits on it, and its `__poll…` form hands back the future.
//!
//! The waits a machine parks on the event loop are deliberately absent: they
//! drive the reactor on an already non-blocking descriptor, and handing each
//! readiness poll to a worker would spend a worker per tick.

use axle_runtime::blocker::{hand_off_blocking, BlockingCall};
use axle_runtime::exception;

use crate::native::errors::{AxleError, AxleResult};

/// Run a blocking call off the carrier, or in this frame when the thread has
/// nothing else filed, and answer its value.
///
/// **The caller holds no lock across this call.** What crosses to the worker is
/// the raw handle and the owner's close mark ([`super::sys::BlockingWait`]),
/// never the descriptor: the caller keeps its `Arc<Sock>` clone in its own
/// frame, so the closing `Drop` runs at the last owner, never under a worker
/// inside the syscall. A held lock would deadlock: a sibling wanting the same
/// socket runs on the very thread the park stopped.
///
/// `work` is `'static`, so a read or a write owns its buffer and the caller
/// copies the bytes back.
///
/// No value back — the call raised, or its worker panicked — means the
/// `(class, message)` pair is already armed on this thread's slot; this maps it
/// to [`AxleError::AlreadyRaised`], which the raising helpers leave alone.
pub(crate) fn offload<T>(work: impl FnOnce() -> T + Send + 'static) -> AxleResult<T>
where
    T: Send + 'static,
{
    hand_off_blocking(work).ok_or(AxleError::AlreadyRaised)
}

/// The call of a native whose surface declares no exception: work that came back
/// with no value answers `fallback`, and the raise the door armed is taken off
/// this thread's slot and freed.
///
/// Left armed, the next unrelated call that polls would catch it as its own.
pub(crate) fn call_or<T, W>(
    work: W,
    fallback: T,
) -> BlockingCall<W, impl FnOnce(Option<T>) -> T + 'static>
where
    T: Send + 'static,
    W: FnOnce() -> T + Send + 'static,
{
    BlockingCall {
        work,
        finish: move |answered: Option<T>| {
            answered.unwrap_or_else(|| {
                discard_pending_raise();
                fallback
            })
        },
    }
}

/// Take the raise armed on this thread's slot, if any, and free it.
fn discard_pending_raise() {
    // SAFETY: the take hands this thread's armed exception (or null) to this
    // frame as its one owner, and the free releases it exactly once; both are
    // null- and placeholder-safe.
    unsafe { exception::axle_exception_free(exception::axle_take_exception()) };
}

#[cfg(test)]
mod tests {
    use axle_runtime::marshal::AxleException;

    use super::*;

    /// A raise left armed by a native that declares none is taken off the
    /// slot: the next call that polls must find it empty.
    #[test]
    fn test_discard_pending_raise_empties_the_slot() {
        AxleException::raise(
            axle_common::lang::exception_name::IO_EXCEPTION,
            "left armed",
        );
        discard_pending_raise();
        // SAFETY: reads this thread's exception slot.
        assert!(!unsafe { exception::axle_has_exception() });
    }

    /// A call that answered keeps its value; nothing is discarded.
    #[test]
    fn test_call_or_answers_the_value_of_a_call_that_returned() {
        assert_eq!(call_or(|| 7, 0).wait(), 7);
    }

    /// Work that raised answers the fallback and leaves nothing armed.
    #[test]
    fn test_call_or_answers_the_fallback_of_a_call_that_raised() {
        let raising = || {
            AxleException::raise(
                axle_common::lang::exception_name::IO_EXCEPTION,
                "raised by the work",
            );
            7
        };
        assert_eq!(call_or(raising, 0).wait(), 0);
        // SAFETY: reads this thread's exception slot.
        assert!(!unsafe { exception::axle_has_exception() });
    }
}
