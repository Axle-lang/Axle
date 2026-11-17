//! The property facts a caller states about one allocation site.
//!
//! Every field is a property of the storage — does it outlive its frame, where
//! does it leave — never the spelling of the node that allocated it.

use super::{release::LeakReason, retention::Retention};

/// How far the allocation reaches beyond the code that makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Escape {
    /// Never leaves the frame.
    Confined,
    /// Leaves the slot it was written to, never the frame.
    OutlivesItsSlot,
    /// Leaves the frame.
    Escapes,
}

/// Whether the constructor that fills the allocation can raise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConstructorRaising {
    /// It cannot, so there is no raising path to decide.
    CannotRaise,
    /// It can; `receiver` is what it does with the block it fills.
    MayRaise {
        /// The constructor's retention of its receiver.
        receiver: Retention,
    },
}

/// Whether a departure happens on every path or only on some.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DepartureReach<L> {
    /// On every path that reaches the frame's exit.
    Always,
    /// On some paths; `flag` records at run time which one was taken.
    Conditional {
        /// The runtime flag the frame's exit can test.
        flag: L,
    },
}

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
    /// Shared under a count: the last drop releases.
    Counted,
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

/// One way the value leaves the frame, and on which paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Departure<L, T> {
    /// What the value is handed to.
    pub kind: DepartureKind<T>,
    /// On which paths.
    pub reach: DepartureReach<L>,
}

/// The facts one allocation site is decided from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteFacts<L, T> {
    /// How far the allocation reaches.
    pub escape: Escape,
    /// Whether, and how, the constructor raises.
    pub constructor: ConstructorRaising,
    /// Every way the value leaves the frame.
    pub departures: Vec<Departure<L, T>>,
}
