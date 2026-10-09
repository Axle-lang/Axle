//! The exception state of one execution context: what a switch parks with the
//! context that leaves and installs for the one that enters.
//!
//! The slot, the placeholder and the message buffer are thread-locals, while a
//! carrier runs many tasks on one thread. Left in place they would be shared: a
//! sibling's post-call poll would find another task's raise, and a parked
//! `catch e` would read a sibling's message. So they move with the context, as
//! the arena does (`crate::arena::slot`): both sides call [`swap`] around every
//! switch.

use super::payload::{self, SavedPayload};
use super::slot::{self, EMPTY_SLOT};

/// One context's exception state while another context runs on its thread.
pub(crate) struct ContextExceptions {
    pending: (*mut u8, u32),
    payload: SavedPayload,
}

impl ContextExceptions {
    /// The state of a context with nothing in flight and nothing caught.
    pub(crate) const fn empty() -> ContextExceptions {
        ContextExceptions {
            pending: EMPTY_SLOT,
            payload: SavedPayload::empty(),
        }
    }
}

/// Exchange this thread's exception state with `saved`.
///
/// A switch calls it with the entering context's state on the way in and the
/// same value on the way back out, so the two calls are a round trip.
pub(crate) fn swap(saved: &mut ContextExceptions) {
    slot::swap_pending(&mut saved.pending);
    payload::swap_payload(&mut saved.payload);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exception::{axle_has_exception, axle_take_exception, throw_native_str};

    fn message() -> Option<String> {
        let ptr = payload::placeholder_addr();
        // SAFETY: the placeholder is this thread's own and outlives the read.
        unsafe { payload::message_of(ptr) }.map(str::to_owned)
    }

    /// A raise pending in one context is not what the other context's poll
    /// finds, and it is still there when its own context comes back.
    #[test]
    fn test_swap_parks_a_pending_raise_with_its_context() {
        let mut other = ContextExceptions::empty();
        // SAFETY: a native throw on this test's own thread.
        unsafe { throw_native_str("IllegalStateException", "mine") };
        assert!(unsafe { axle_has_exception() });
        swap(&mut other);
        assert!(
            !unsafe { axle_has_exception() },
            "the entering context has nothing in flight"
        );
        swap(&mut other);
        assert!(
            unsafe { axle_has_exception() },
            "the raise came back with its context"
        );
        assert_eq!(message().as_deref(), Some("mine"));
        unsafe { axle_take_exception() };
    }

    /// A caught native exception's message survives a sibling's native throw
    /// made while its context was parked — the placeholder address the catch
    /// holds reads its own message again once the context is back.
    #[test]
    fn test_swap_keeps_a_caught_message_from_a_siblings_throw() {
        let mut sibling = ContextExceptions::empty();
        // SAFETY: a native throw on this test's own thread.
        unsafe { throw_native_str("IllegalStateException", "caught by the parked context") };
        let bound = unsafe { axle_take_exception() };
        swap(&mut sibling);
        // SAFETY: as above.
        unsafe {
            throw_native_str(
                "IllegalStateException",
                "a sibling's much longer message that forces the buffer to grow",
            )
        };
        unsafe { axle_take_exception() };
        swap(&mut sibling);
        // SAFETY: `bound` is this thread's placeholder, live for the test.
        let read = unsafe { payload::message_of(bound) }.map(str::to_owned);
        assert_eq!(read.as_deref(), Some("caught by the parked context"));
    }
}
