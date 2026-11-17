//! The rule table: [`decide`] turns [`SiteFacts`] into one [`Decision`].
//!
//! Pure and total. Each input shape answers with exactly one owner per path, or
//! with [`ReleaseOwner::Unproven`] naming the refusal; no arm is a default, so a
//! new fact or variant must be handled here before it compiles.

use super::{
    facts::{ConstructorRaising, Departure, DepartureKind, DepartureReach, Escape, SiteFacts},
    release::{Decision, LeakReason, Refusal, ReleaseOwner},
    retention::Retention,
};

/// Decide who releases the allocation `facts` describes.
#[must_use = "a decision nobody files is a release nobody emits"]
pub fn decide<L: Clone, T: Clone>(facts: &SiteFacts<L, T>) -> Decision<L, T> {
    Decision {
        normal: normal_owner(facts),
        unwind: unwind_owner(facts.constructor),
    }
}

fn normal_owner<L: Clone, T: Clone>(facts: &SiteFacts<L, T>) -> ReleaseOwner<L, T> {
    match (facts.departures.as_slice(), facts.escape) {
        ([], Escape::Confined | Escape::OutlivesItsSlot) => ReleaseOwner::Frame,
        ([], Escape::Escapes) => ReleaseOwner::Unproven {
            reason: Refusal::NoRuleClaimed,
        },
        ([only], _) => departure_owner(only),
        ([_, _, ..], _) => ReleaseOwner::Unproven {
            reason: Refusal::TwoRulesClaimed,
        },
    }
}

/// A conditional departure leaves the frame owing the release on the other
/// paths, which is a flag-guarded exit; a counted or joined or declared-leaked
/// value is answered by what it is, whichever paths reach it.
fn departure_owner<L: Clone, T: Clone>(departure: &Departure<L, T>) -> ReleaseOwner<L, T> {
    match &departure.kind {
        DepartureKind::Counted => ReleaseOwner::Counted,
        DepartureKind::Join { join } => ReleaseOwner::FrameAfterJoin { join: join.clone() },
        DepartureKind::Leaks { reason } => ReleaseOwner::Leaked { reason: *reason },
        DepartureKind::Launch => on_reach(&departure.reach, ReleaseOwner::Task),
        DepartureKind::OwnParam => on_reach(&departure.reach, ReleaseOwner::Callee),
        DepartureKind::Container => on_reach(&departure.reach, ReleaseOwner::Container),
        DepartureKind::Field => on_reach(&departure.reach, ReleaseOwner::Field),
    }
}

fn on_reach<L: Clone, T>(
    reach: &DepartureReach<L>,
    always: ReleaseOwner<L, T>,
) -> ReleaseOwner<L, T> {
    match reach {
        DepartureReach::Always => always,
        DepartureReach::Conditional { flag } => ReleaseOwner::FrameFlagged { flag: flag.clone() },
    }
}

/// A constructor that parks or may park its receiver leaves a block something
/// else holds, so freeing it on the raising path would free live storage.
fn unwind_owner<L, T>(constructor: ConstructorRaising) -> Option<ReleaseOwner<L, T>> {
    match constructor {
        ConstructorRaising::CannotRaise => None,
        ConstructorRaising::MayRaise { receiver } => Some(match receiver {
            Retention::Contained => ReleaseOwner::Unwind,
            Retention::Kept { .. } => ReleaseOwner::Leaked {
                reason: LeakReason::ReceiverParked,
            },
            Retention::Unread => ReleaseOwner::Leaked {
                reason: LeakReason::ReceiverUnread,
            },
        }),
    }
}
