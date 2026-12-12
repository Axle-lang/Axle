//! What a function keeps of one of its inputs (the receiver or an argument).
//!
//! A verdict sema stamps on a function and every later pass reads, so the walk
//! that answers it and the walk that consumes it cannot disagree.

/// Where an input is kept when a function does not contain it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KeptAt {
    /// Stored away into storage that outlives the call: a field, an element, a
    /// global or a container slot. The walks do not tell these apart, and no
    /// reader asks which.
    Field,
    /// Captured by a closure.
    Closure,
    /// Handed to a launched task.
    Launch,
    /// Returned to the caller.
    Returned,
    /// Carried by a raised exception.
    Thrown,
    /// Passed to a callee that keeps it.
    Callee,
    /// Reached a position the caller's walk does not model, which it reads as
    /// keeping the input rather than guess that it does not.
    Unmodelled,
}

/// What a function does with one of its inputs (receiver or argument).
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Retention {
    /// The input does not outlive the call.
    Contained,
    /// The input is kept somewhere that outlives the call.
    Kept {
        /// Where it is kept.
        at: KeptAt,
    },
    /// The function could not be read, so nothing is claimed about the input.
    Unread,
}

/// A function no solve has answered for claims nothing about its input.
impl Default for Retention {
    fn default() -> Self {
        Retention::Unread
    }
}

impl Retention {
    /// Position in the severity order a solve climbs: contained, unread, kept.
    fn severity(self) -> u8 {
        match self {
            Retention::Contained => 0,
            Retention::Unread => 1,
            Retention::Kept { .. } => 2,
        }
    }

    /// The worse of two verdicts; on a tie the first is kept, so the place an
    /// input was first found parked is the one reported.
    pub fn worst(self, other: Retention) -> Retention {
        match other.severity() > self.severity() {
            true => other,
            false => self,
        }
    }
}
