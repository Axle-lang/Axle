//! The property facts a caller states about one allocation site.
//!
//! Every field is a property of the storage — does it outlive its frame, where
//! does it leave — never the spelling of the node that allocated it.

use super::{
    release::{LeakReason, ReclaimingTier},
    retention::Retention,
};

/// How far the allocation reaches beyond the code that makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Escape {
    /// Never leaves the frame.
    Confined,
    /// Leaves the slot it was written to, never the frame.
    OutlivesItsSlot,
    /// Leaves the frame.
    Escapes,
    /// Lives in a tier that reclaims it whole, wherever the value goes: the
    /// departures of such a value change who holds it, never who releases it.
    HeldByTier {
        /// The tier that reclaims it.
        tier: ReclaimingTier,
    },
    /// Is the value a store takes out of the place it was written to. The site
    /// is the store, not an allocation: the value ends there, and the store's
    /// own reclaim is its releaser unless a departure or a declared leak says
    /// otherwise.
    Displaced,
}

/// Whether the constructor that fills the allocation can raise. `F` names a
/// field of the object it builds.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ConstructorRaising<F> {
    /// It cannot, so there is no raising path to decide.
    CannotRaise,
    /// It can; `receiver` is what it does with the block it fills.
    MayRaise {
        /// The constructor's retention of its receiver.
        receiver: Retention,
        /// The fields the object's teardown would release as their sole
        /// holder, so each is the constructor's to release once it has
        /// written it, in declaration order.
        sole_fields: Vec<F>,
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
    /// From one statement of the frame's own block on: until it, the frame
    /// still owns the value, and every exit before it releases.
    FromStatement,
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

/// One way the value leaves the frame, and on which paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Departure<L, T> {
    /// What the value is handed to.
    pub kind: DepartureKind<T>,
    /// On which paths.
    pub reach: DepartureReach<L>,
}

/// Every way the value leaves the frame, shaped by the paths they lie on.
///
/// The shape is what separates one rule per path from two rules on one path:
/// a value moved to an `own` parameter in the `if` and stored into a field in
/// the `else` departs once on every path, where the same two departures in
/// sequence would each claim the release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Departures<L, T> {
    /// The value never leaves the frame.
    None,
    /// One departure.
    One(Departure<L, T>),
    /// Departures on mutually exclusive branches: at most one runs on any
    /// path, and `flag` records at run time whether one did.
    Exclusive {
        /// The runtime flag the frame's exit can test.
        flag: L,
        /// What the value is handed to on each branch that hands it on.
        arms: Vec<DepartureKind<T>>,
    },
    /// Departures that can run on one path, each claiming the release.
    Stacked(Vec<Departure<L, T>>),
}

/// The facts one allocation site is decided from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteFacts<L, T, F> {
    /// How far the allocation reaches.
    pub escape: Escape,
    /// Whether, and how, the constructor raises.
    pub constructor: ConstructorRaising<F>,
    /// Every way the value leaves the frame.
    pub departures: Departures<L, T>,
}
