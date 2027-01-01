//! Twisted inputs to the rule table: one departure kind under each reach, arms
//! that agree or differ, empty and single-element shapes, and the unwind half
//! read on its own.

use axle_hir_core::verdict::{DepartureKind, KeptAt, LeakReason, Retention, UnwindOwner};

use super::*;

const NATIVE: LeakReason = LeakReason::NativeOwned;

fn facts_with(escape: Escape, departures: Departures<&'static str, &'static str>) -> Facts {
    SiteFacts {
        escape,
        constructor: ConstructorRaising::CannotRaise,
        departures,
    }
}

fn exclusive(escape: Escape, arms: Vec<DepartureKind<&'static str>>) -> Facts {
    facts_with(escape, Departures::Exclusive { flag: FLAG, arms })
}

fn stacked(escape: Escape, departures: Vec<Dep>) -> Facts {
    facts_with(escape, Departures::Stacked(departures))
}

fn single(escape: Escape, departure: Dep) -> Facts {
    facts_with(escape, Departures::One(departure))
}

fn reached(kind: DepartureKind<&'static str>, reach: DepartureReach<&'static str>) -> Dep {
    Departure { kind, reach }
}

fn on_every_path(kind: DepartureKind<&'static str>) -> Dep {
    reached(kind, DepartureReach::Always)
}

fn on_some_paths(kind: DepartureKind<&'static str>) -> Dep {
    reached(kind, DepartureReach::Conditional { flag: FLAG })
}

fn from_a_statement(kind: DepartureKind<&'static str>) -> Dep {
    reached(kind, DepartureReach::FromStatement)
}

fn every_reach() -> [DepartureReach<&'static str>; 3] {
    [
        DepartureReach::Always,
        DepartureReach::Conditional { flag: FLAG },
        DepartureReach::FromStatement,
    ]
}

#[test]
fn test_decide_exclusive_without_arms_stays_with_the_frame_when_confined() {
    let d = decide(&exclusive(Escape::Confined, vec![]));
    assert_eq!(d.normal, Owner::Frame);
}

#[test]
fn test_decide_exclusive_without_arms_is_reclaimed_by_the_store_when_displaced() {
    let d = decide(&exclusive(Escape::Displaced, vec![]));
    assert_eq!(d.normal, Owner::StoreReclaims);
}

#[test]
fn test_decide_exclusive_without_arms_refuses_an_escape_nobody_claims() {
    let d = decide(&exclusive(Escape::Escapes, vec![]));
    assert_eq!(
        d.normal,
        Owner::Unproven {
            reason: Refusal::NoRuleClaimed
        }
    );
}

#[test]
fn test_decide_stacked_without_departures_stays_with_the_frame_for_a_frame_escape() {
    for escape in [Escape::Confined, Escape::OutlivesItsSlot] {
        let d = decide(&stacked(escape, vec![]));
        assert_eq!(d.normal, Owner::Frame, "{escape:?}");
    }
}

#[test]
fn test_decide_stacked_of_one_departure_answers_that_departure_alone() {
    let always = decide(&stacked(
        Escape::Confined,
        vec![on_every_path(DepartureKind::Container)],
    ));
    assert_eq!(always.normal, Owner::Container);
    let some = decide(&stacked(
        Escape::Confined,
        vec![on_some_paths(DepartureKind::Container)],
    ));
    assert_eq!(some.normal, Owner::FrameFlagged { flag: FLAG });
}

#[test]
fn test_decide_a_leak_is_answered_by_its_reason_whatever_its_reach() {
    for reach in every_reach() {
        let d = decide(&single(
            Escape::Confined,
            reached(DepartureKind::Leaks { reason: NATIVE }, reach.clone()),
        ));
        assert_eq!(d.normal, Owner::Leaked { reason: NATIVE }, "{reach:?}");
    }
}

#[test]
fn test_decide_a_counted_value_is_counted_whatever_its_reach() {
    for reach in every_reach() {
        let d = decide(&single(
            Escape::Confined,
            reached(DepartureKind::Counted, reach.clone()),
        ));
        assert_eq!(d.normal, Owner::Counted, "{reach:?}");
    }
}

#[test]
fn test_decide_a_join_names_its_join_whatever_its_reach() {
    for reach in every_reach() {
        let d = decide(&single(
            Escape::Confined,
            reached(DepartureKind::Join { join: JOIN }, reach.clone()),
        ));
        assert_eq!(d.normal, Owner::FrameAfterJoin { join: JOIN }, "{reach:?}");
    }
}

#[test]
fn test_decide_a_launch_answers_the_task_only_on_every_path() {
    let always = decide(&single(
        Escape::Confined,
        on_every_path(DepartureKind::Launch),
    ));
    assert_eq!(always.normal, Owner::Task);
    let some = decide(&single(
        Escape::Confined,
        on_some_paths(DepartureKind::Launch),
    ));
    assert_eq!(some.normal, Owner::FrameFlagged { flag: FLAG });
    let statement = decide(&single(
        Escape::Confined,
        from_a_statement(DepartureKind::Launch),
    ));
    assert_eq!(statement.normal, Owner::Frame);
}

#[test]
fn test_decide_an_into_count_answers_its_reach() {
    let cases = [
        (on_every_path(DepartureKind::IntoCount), Owner::Counted),
        (
            on_some_paths(DepartureKind::IntoCount),
            Owner::FrameFlagged { flag: FLAG },
        ),
        (from_a_statement(DepartureKind::IntoCount), Owner::Frame),
    ];
    for (departure, owner) in cases {
        let d = decide(&single(Escape::Confined, departure));
        assert_eq!(d.normal, owner);
    }
}

#[test]
fn test_decide_a_container_or_a_field_departure_is_flagged_on_a_conditional_path() {
    for kind in [DepartureKind::Container, DepartureKind::Field] {
        let flagged = decide(&single(Escape::Confined, on_some_paths(kind.clone())));
        assert_eq!(flagged.normal, Owner::FrameFlagged { flag: FLAG });
        let statement = decide(&single(Escape::Confined, from_a_statement(kind)));
        assert_eq!(statement.normal, Owner::Frame);
    }
}

#[test]
fn test_decide_exclusive_arms_of_a_launch_and_an_own_parameter_agree_on_the_flag() {
    let d = decide(&exclusive(
        Escape::Confined,
        vec![DepartureKind::Launch, DepartureKind::OwnParam],
    ));
    assert_eq!(d.normal, Owner::FrameFlagged { flag: FLAG });
}

#[test]
fn test_decide_exclusive_arms_where_one_leaks_are_mixed() {
    let d = decide(&exclusive(
        Escape::Confined,
        vec![
            DepartureKind::Container,
            DepartureKind::Leaks { reason: NATIVE },
        ],
    ));
    assert_eq!(
        d.normal,
        Owner::Unproven {
            reason: Refusal::MixedArms
        }
    );
}

#[test]
fn test_decide_exclusive_arms_of_a_count_and_a_launch_are_mixed() {
    let d = decide(&exclusive(
        Escape::Confined,
        vec![DepartureKind::Counted, DepartureKind::Launch],
    ));
    assert_eq!(
        d.normal,
        Owner::Unproven {
            reason: Refusal::MixedArms
        }
    );
}

#[test]
fn test_decide_a_tier_held_value_ignores_mixed_exclusive_arms() {
    let tier = ReclaimingTier::FrameSlot;
    let d = decide(&exclusive(
        Escape::HeldByTier { tier },
        vec![
            DepartureKind::Container,
            DepartureKind::Leaks { reason: NATIVE },
        ],
    ));
    assert_eq!(d.normal, Owner::TierReclaims { tier });
}

#[test]
fn test_decide_an_escape_refused_on_the_normal_path_still_decides_the_unwind() {
    let facts: SiteFacts<&'static str, &'static str, u32> = SiteFacts {
        escape: Escape::Escapes,
        constructor: ConstructorRaising::MayRaise {
            receiver: Retention::Contained,
            sole_fields: vec![1, 2],
        },
        departures: Departures::None,
    };
    let d = decide(&facts);
    assert!(d.is_unproven());
    assert_eq!(
        d.unwind,
        Some(UnwindOwner::Allocation { fields: vec![1, 2] })
    );
}

#[test]
fn test_decide_unwind_a_parked_receiver_leaks_and_frees_no_field() {
    let constructor = ConstructorRaising::MayRaise {
        receiver: Retention::Kept { at: KeptAt::Field },
        sole_fields: vec![4u32],
    };
    assert_eq!(
        decide_unwind(&constructor),
        Some(UnwindOwner::Leaked {
            reason: LeakReason::ReceiverParked
        })
    );
}

#[test]
fn test_decide_unwind_an_unread_receiver_leaks_as_unread() {
    let constructor = ConstructorRaising::MayRaise {
        receiver: Retention::Unread,
        sole_fields: vec![4u32],
    };
    assert_eq!(
        decide_unwind(&constructor),
        Some(UnwindOwner::Leaked {
            reason: LeakReason::ReceiverUnread
        })
    );
}

#[test]
fn test_decide_unwind_a_contained_receiver_with_no_sole_field_frees_nothing() {
    let constructor = ConstructorRaising::MayRaise {
        receiver: Retention::Contained,
        sole_fields: Vec::<u32>::new(),
    };
    assert_eq!(
        decide_unwind(&constructor),
        Some(UnwindOwner::Allocation { fields: vec![] })
    );
}

#[test]
fn test_decide_unwind_a_constructor_that_cannot_raise_has_no_owner() {
    assert_eq!(decide_unwind::<u32>(&ConstructorRaising::CannotRaise), None);
}

#[test]
fn test_decision_is_unproven_reads_the_normal_path_only() {
    let unwind_leaked = Some(UnwindOwner::Leaked {
        reason: LeakReason::ReceiverUnread,
    });
    let frame: Decision<&'static str, &'static str, u32> = Decision {
        normal: Owner::Frame,
        unwind: unwind_leaked.clone(),
    };
    assert!(!frame.is_unproven());
    let refused: Decision<&'static str, &'static str, u32> = Decision {
        normal: Owner::Unproven {
            reason: Refusal::MixedArms,
        },
        unwind: unwind_leaked,
    };
    assert!(refused.is_unproven());
}

#[test]
fn test_release_owner_a_tier_reclaim_is_not_unproven() {
    for tier in [ReclaimingTier::FrameSlot, ReclaimingTier::ArenaRewind] {
        let owner: Owner = ReleaseOwner::TierReclaims { tier };
        assert!(!owner.is_unproven(), "{tier:?}");
    }
}
