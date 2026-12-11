//! The way a value leaves the frame that allocated it.

use super::unwind_owner::LeakReason;

/// The way a value leaves the frame that allocated it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DepartureKind<T> {
    /// Handed to a launched task that releases it.
    Launch,
    /// Passed to a callee's `own` parameter.
    OwnParam,
    /// Moved into a container slot.
    Container,
    /// Stored into an owned field.
    Field,
    /// Handed to a holder the producer proves without naming: the caller that
    /// receives a returned value, a handler that receives a thrown one, a place
    /// the frame does not reclaim.
    HandedOn,
    /// Released by a `drop` the program writes, where it is written rather
    /// than at the frame's exit.
    Dropped,
    /// Shared under a count: the last drop releases.
    Counted,
    /// An owned value that becomes counted storage at this door (`share x`):
    /// from the door on the count releases it, and on a path that skips the
    /// door the frame still owns it.
    IntoCount,
    /// Returned by a join, the frame releasing after it.
    Join {
        /// The join that returns it.
        join: T,
    },
    /// Left unreleased on purpose.
    Leaks {
        /// Why.
        reason: LeakReason,
    },
}
