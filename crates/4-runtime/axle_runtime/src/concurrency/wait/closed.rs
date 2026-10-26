//! The answer of a wait whose primitive was released while it waited.
//!
//! A primitive the program lets go of while a task is parked on it is not
//! freed under the waiter — the waiter holds a share — but nothing would ever
//! satisfy it either. Each primitive therefore closes, like a channel: it wakes
//! its waiters once, and a wait that is not satisfied answers [`Closed`].
//!
//! Satisfaction wins over closure: a wait whose condition holds is answered
//! with its value even on a closed primitive, so a closure never takes away
//! what was already available.

use super::Poll;

/// The primitive was closed before the wait could be satisfied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closed;

/// Whether a primitive still accepts waits that can be satisfied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Openness {
    Open,
    /// Released by the program: no later release will satisfy a waiter.
    Shut,
}

/// A primitive's predicate result, read on a primitive that may be closed:
/// the value if the wait is satisfied, [`Closed`] if it is not and never will
/// be, pending otherwise.
pub(super) fn or_closed<T>(taken: Poll<T>, openness: Openness) -> Poll<Result<T, Closed>> {
    match taken {
        Poll::Ready(value) => Poll::Ready(Ok(value)),
        Poll::Pending if openness == Openness::Shut => Poll::Ready(Err(Closed)),
        Poll::Pending => Poll::Pending,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_or_closed_prefers_the_value_over_the_closure() {
        assert!(matches!(
            or_closed(Poll::Ready(3), Openness::Shut),
            Poll::Ready(Ok(3))
        ));
    }

    #[test]
    fn test_or_closed_answers_closed_only_for_an_unsatisfied_wait() {
        assert!(matches!(
            or_closed::<()>(Poll::Pending, Openness::Shut),
            Poll::Ready(Err(Closed))
        ));
        assert!(matches!(
            or_closed::<()>(Poll::Pending, Openness::Open),
            Poll::Pending
        ));
    }
}
