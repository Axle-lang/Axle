//! The rule table: [`decide`] turns [`SiteFacts`] into one [`Decision`].
//!
//! Pure and total. Each input shape answers with exactly one owner per path, or
//! with [`ReleaseOwner::Unproven`] naming the refusal; no arm is a default, so a
//! new fact or variant must be handled here before it compiles.

use axle_hir_core::verdict::{DepartureKind, LeakReason, Retention, UnwindOwner};

use super::{
    facts::{ConstructorRaising, Departure, DepartureReach, Departures, Escape, SiteFacts},
    release::{Decision, Refusal, ReleaseOwner},
};

/// Decide who releases the allocation `facts` describes.
#[must_use = "a decision nobody files is a release nobody emits"]
pub fn decide<L: Clone + PartialEq, T: Clone + PartialEq, F: Clone>(
    facts: &SiteFacts<L, T, F>,
) -> Decision<L, T, F> {
    Decision {
        normal: normal_owner(facts),
        unwind: decide_unwind(&facts.constructor),
    }
}

/// A shape that carries fewer departures than its name promises answers as the
/// shape it is: an empty list departs nowhere, a list of one departs once.
fn normal_owner<L: Clone + PartialEq, T: Clone + PartialEq, F>(
    facts: &SiteFacts<L, T, F>,
) -> ReleaseOwner<L, T> {
    if let Escape::HeldByTier { tier } = facts.escape {
        return ReleaseOwner::TierReclaims { tier };
    }
    match &facts.departures {
        Departures::None => staying_owner(facts.escape),
        Departures::One(only) => departure_owner(only),
        Departures::Exclusive { flag, arms } => match arms.as_slice() {
            [] => staying_owner(facts.escape),
            [first, rest @ ..] => exclusive_owner(flag, first, rest),
        },
        Departures::Stacked(stacked) => match stacked.as_slice() {
            [] => staying_owner(facts.escape),
            [only] => departure_owner(only),
            [_, _, ..] => ReleaseOwner::Unproven {
                reason: Refusal::TwoRulesClaimed,
            },
        },
    }
}

/// A value that never departs is the frame's, unless it reaches past the frame
/// with nothing to account for where it went.
fn staying_owner<L, T>(escape: Escape) -> ReleaseOwner<L, T> {
    match escape {
        Escape::Confined | Escape::OutlivesItsSlot => ReleaseOwner::Frame,
        Escape::Displaced => ReleaseOwner::StoreReclaims,
        Escape::Escapes => ReleaseOwner::Unproven {
            reason: Refusal::NoRuleClaimed,
        },
        Escape::HeldByTier { tier } => ReleaseOwner::TierReclaims { tier },
    }
}

/// Each branch is decided as a conditional departure of its own; the site has
/// an owner only when every branch names the same one. Transfers on every
/// branch all leave the frame flag-guarded, so they agree.
fn exclusive_owner<L: Clone + PartialEq, T: Clone + PartialEq>(
    flag: &L,
    first: &DepartureKind<T>,
    rest: &[DepartureKind<T>],
) -> ReleaseOwner<L, T> {
    let arm_owner = |kind: &DepartureKind<T>| {
        departure_owner(&Departure {
            kind: kind.clone(),
            reach: DepartureReach::Conditional { flag: flag.clone() },
        })
    };
    let owner = arm_owner(first);
    match rest.iter().all(|kind| arm_owner(kind) == owner) {
        true => owner,
        false => ReleaseOwner::Unproven {
            reason: Refusal::MixedArms,
        },
    }
}

/// A conditional departure leaves the frame owing the release on the other
/// paths, which is a flag-guarded exit, and one that starts at a statement
/// leaves the frame owning the value until it; a counted or joined or declared-leaked
/// value is answered by what it is, whichever paths reach it.
///
/// A value born counted has no path on which the frame owns it. A value that
/// becomes counted at a door is a transfer like any other: the frame still
/// owns it on every path that skips the door.
fn departure_owner<L: Clone, T: Clone>(departure: &Departure<L, T>) -> ReleaseOwner<L, T> {
    match &departure.kind {
        DepartureKind::Counted => ReleaseOwner::Counted,
        DepartureKind::IntoCount => on_reach(&departure.reach, ReleaseOwner::Counted),
        DepartureKind::Join { join } => ReleaseOwner::FrameAfterJoin { join: join.clone() },
        DepartureKind::Leaks { reason } => ReleaseOwner::Leaked { reason: *reason },
        DepartureKind::Launch => on_reach(&departure.reach, ReleaseOwner::Task),
        DepartureKind::OwnParam => on_reach(&departure.reach, ReleaseOwner::Callee),
        DepartureKind::Container => on_reach(&departure.reach, ReleaseOwner::Container),
        DepartureKind::Field => on_reach(&departure.reach, ReleaseOwner::Field),
        DepartureKind::HandedOn => on_reach(&departure.reach, ReleaseOwner::HandedOn),
        DepartureKind::Dropped => on_reach(&departure.reach, ReleaseOwner::Dropped),
    }
}

/// The owner a departure of one kind has on the paths its reach covers.
///
/// A [`DepartureReach::FromStatement`] departure answers [`ReleaseOwner::Frame`]
/// whatever `owner` its kind names: the owner stamped here is the frame's duty on the exits
/// *before* the statement, which is all `FromStatement` promises. The statement
/// itself is the transfer, so the kind's owner takes the value there and the
/// frame has no exit past it that could release the same storage.
fn on_reach<L: Clone, T>(
    reach: &DepartureReach<L>,
    always: ReleaseOwner<L, T>,
) -> ReleaseOwner<L, T> {
    match reach {
        DepartureReach::Always => always,
        DepartureReach::Conditional { flag } => ReleaseOwner::FrameFlagged { flag: flag.clone() },
        DepartureReach::FromStatement => ReleaseOwner::Frame,
    }
}

/// Decide who releases the block a raising constructor abandons — the half of
/// [`decide`] that reads the constructor alone, so a caller that knows nothing
/// yet of the normal path asks it without stating facts it does not hold.
///
/// A constructor that parks or may park its receiver leaves a block something
/// else holds, so freeing it on the raising path would free live storage, and
/// the fields it names are reachable from that holder the same way.
#[must_use = "a raising-path owner nobody stamps is a block nobody releases"]
pub fn decide_unwind<F: Clone>(constructor: &ConstructorRaising<F>) -> Option<UnwindOwner<F>> {
    match constructor {
        ConstructorRaising::CannotRaise => None,
        ConstructorRaising::MayRaise {
            receiver,
            sole_fields,
        } => Some(match receiver {
            Retention::Contained => UnwindOwner::Allocation {
                fields: sole_fields.clone(),
            },
            Retention::Kept { .. } => UnwindOwner::Leaked {
                reason: LeakReason::ReceiverParked,
            },
            Retention::Unread => UnwindOwner::Leaked {
                reason: LeakReason::ReceiverUnread,
            },
        }),
    }
}
