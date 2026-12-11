//! The rule table: which owner each site's facts name.

use super::*;

/// The departures of one path, in the shape an adapter states them.
fn on_one_path(departures: Vec<Dep>) -> Departures<&'static str, &'static str> {
    match departures.len() {
        0 => Departures::None,
        1 => Departures::One(departures.into_iter().next().expect("one departure")),
        _ => Departures::Stacked(departures),
    }
}

pub(super) fn site(escape: Escape, departures: Vec<Dep>) -> Facts {
    SiteFacts {
        escape,
        constructor: ConstructorRaising::CannotRaise,
        departures: on_one_path(departures),
    }
}

fn exclusive(escape: Escape, arms: Vec<DepartureKind<&'static str>>) -> Facts {
    SiteFacts {
        escape,
        constructor: ConstructorRaising::CannotRaise,
        departures: Departures::Exclusive { flag: FLAG, arms },
    }
}

pub(super) fn always(kind: DepartureKind<&'static str>) -> Dep {
    Departure {
        kind,
        reach: DepartureReach::Always,
    }
}

fn conditional(kind: DepartureKind<&'static str>) -> Dep {
    Departure {
        kind,
        reach: DepartureReach::Conditional { flag: FLAG },
    }
}

fn from_statement(kind: DepartureKind<&'static str>) -> Dep {
    Departure {
        kind,
        reach: DepartureReach::FromStatement,
    }
}

fn raising(receiver: Retention) -> Facts {
    raising_with_fields(receiver, vec![])
}

fn raising_with_fields(receiver: Retention, sole_fields: Vec<u32>) -> Facts {
    SiteFacts {
        escape: Escape::Confined,
        constructor: ConstructorRaising::MayRaise {
            receiver,
            sole_fields,
        },
        departures: Departures::None,
    }
}

#[test]
fn test_decide_confined_no_departure_frame() {
    let d = decide(&site(Escape::Confined, vec![]));
    assert_eq!(d.normal, Owner::Frame);
    assert_eq!(d.unwind, None);
}

#[test]
fn test_decide_conditional_departure_frame_flagged() {
    let d = decide(&site(
        Escape::Confined,
        vec![conditional(DepartureKind::Container)],
    ));
    assert_eq!(d.normal, Owner::FrameFlagged { flag: FLAG });
}

#[test]
fn test_decide_launch_departure_task() {
    let d = decide(&site(Escape::Escapes, vec![always(DepartureKind::Launch)]));
    assert_eq!(d.normal, Owner::Task);
}

#[test]
fn test_decide_own_param_departure_callee() {
    let d = decide(&site(
        Escape::Escapes,
        vec![always(DepartureKind::OwnParam)],
    ));
    assert_eq!(d.normal, Owner::Callee);
}

#[test]
fn test_decide_escapes_with_no_departure_unproven() {
    let d = decide(&site(Escape::Escapes, vec![]));
    assert_eq!(
        d.normal,
        Owner::Unproven {
            reason: Refusal::NoRuleClaimed
        }
    );
}

#[test]
fn test_decide_two_departures_on_one_path_unproven_two_rules() {
    let d = decide(&site(
        Escape::Escapes,
        vec![
            always(DepartureKind::Launch),
            always(DepartureKind::OwnParam),
        ],
    ));
    assert_eq!(
        d.normal,
        Owner::Unproven {
            reason: Refusal::TwoRulesClaimed
        }
    );
}

/// Moved to an `own` parameter on one branch and stored into a field on the
/// other: one departure per path, so the frame owns the value on the paths
/// that kept it, behind the flag.
#[test]
fn test_decide_two_exclusive_departures_frame_flagged() {
    let d = decide(&exclusive(
        Escape::Escapes,
        vec![DepartureKind::OwnParam, DepartureKind::Field],
    ));
    assert_eq!(d.normal, Owner::FrameFlagged { flag: FLAG });
}

/// A count on one branch and a transfer on the other name two owners for one
/// value: no single rule covers both paths.
#[test]
fn test_decide_exclusive_mixed_arms_unproven() {
    let d = decide(&exclusive(
        Escape::Escapes,
        vec![DepartureKind::Counted, DepartureKind::Launch],
    ));
    assert_eq!(
        d.normal,
        Owner::Unproven {
            reason: Refusal::MixedArms
        }
    );
}

/// Branches that agree on an owner that is not a transfer keep it.
#[test]
fn test_decide_exclusive_arms_agreeing_on_a_count_counted() {
    let d = decide(&exclusive(
        Escape::Escapes,
        vec![DepartureKind::Counted, DepartureKind::Counted],
    ));
    assert_eq!(d.normal, Owner::Counted);
}

#[test]
fn test_decide_raising_ctor_contained_unwind_owner_set() {
    assert_eq!(
        decide(&raising(Retention::Contained)).unwind,
        Some(UnwindOwner::Allocation { fields: vec![] })
    );
}

#[test]
fn test_decide_unwind_contained_releases_sole_fields() {
    assert_eq!(
        decide(&raising_with_fields(Retention::Contained, vec![0, 2])).unwind,
        Some(UnwindOwner::Allocation { fields: vec![0, 2] })
    );
}

#[test]
fn test_decide_unwind_parked_releases_no_field() {
    let kept = Retention::Kept { at: KeptAt::Field };
    assert_eq!(
        decide(&raising_with_fields(kept, vec![0])).unwind,
        Some(UnwindOwner::Leaked {
            reason: LeakReason::ReceiverParked
        })
    );
    assert_eq!(
        decide(&raising_with_fields(Retention::Unread, vec![0])).unwind,
        Some(UnwindOwner::Leaked {
            reason: LeakReason::ReceiverUnread
        })
    );
}

#[test]
fn test_decide_raising_ctor_parked_unwind_leaked_receiver_parked() {
    let kept = Retention::Kept { at: KeptAt::Field };
    assert_eq!(
        decide(&raising(kept)).unwind,
        Some(UnwindOwner::Leaked {
            reason: LeakReason::ReceiverParked
        })
    );
}

#[test]
fn test_decide_raising_ctor_unread_unwind_leaked() {
    assert_eq!(
        decide(&raising(Retention::Unread)).unwind,
        Some(UnwindOwner::Leaked {
            reason: LeakReason::ReceiverUnread
        })
    );
}

#[test]
fn test_decide_outlives_its_slot_frame_not_stack() {
    let d = decide(&site(Escape::OutlivesItsSlot, vec![]));
    assert_eq!(d.normal, Owner::Frame);
}

#[test]
fn test_decide_departure_from_a_statement_frame_until_it() {
    let d = decide(&site(
        Escape::Escapes,
        vec![from_statement(DepartureKind::HandedOn)],
    ));
    assert_eq!(d.normal, Owner::Frame);
}

#[test]
fn test_decide_handed_on_names_its_reach() {
    let always_handed = decide(&site(
        Escape::Escapes,
        vec![always(DepartureKind::HandedOn)],
    ));
    assert_eq!(always_handed.normal, Owner::HandedOn);
    let conditionally = decide(&site(
        Escape::Escapes,
        vec![conditional(DepartureKind::HandedOn)],
    ));
    assert_eq!(conditionally.normal, Owner::FrameFlagged { flag: FLAG });
}

/// A `drop` the program writes is the release on the paths it runs on; on the
/// others the frame still owes it, behind the flag that says which ran.
#[test]
fn test_decide_dropped_names_the_drop_or_the_flag() {
    let always_dropped = decide(&site(Escape::Escapes, vec![always(DepartureKind::Dropped)]));
    assert_eq!(always_dropped.normal, Owner::Dropped);
    let dropped_on_some_paths = decide(&site(
        Escape::Escapes,
        vec![conditional(DepartureKind::Dropped)],
    ));
    assert_eq!(
        dropped_on_some_paths.normal,
        Owner::FrameFlagged { flag: FLAG }
    );
}

#[test]
fn test_decide_join_counted_and_declared_leak_answer_by_kind() {
    let join = decide(&site(
        Escape::Escapes,
        vec![conditional(DepartureKind::Join { join: JOIN })],
    ));
    assert_eq!(join.normal, Owner::FrameAfterJoin { join: JOIN });
    let counted = decide(&site(
        Escape::Escapes,
        vec![conditional(DepartureKind::Counted)],
    ));
    assert_eq!(counted.normal, Owner::Counted);
    let leak = decide(&site(
        Escape::Escapes,
        vec![always(DepartureKind::Leaks {
            reason: LeakReason::NativeOwned,
        })],
    ));
    assert_eq!(
        leak.normal,
        Owner::Leaked {
            reason: LeakReason::NativeOwned
        }
    );
}

/// An owned value shared at a door on some paths is the frame's on the others,
/// behind the flag; shared on every path it is the count's. A value born
/// counted stays the count's whatever the reach.
#[test]
fn test_decide_into_count_on_some_paths_frame_flagged() {
    let shared_on_some_paths = decide(&site(
        Escape::Escapes,
        vec![conditional(DepartureKind::IntoCount)],
    ));
    assert_eq!(
        shared_on_some_paths.normal,
        Owner::FrameFlagged { flag: FLAG }
    );
    let shared_always = decide(&site(
        Escape::Escapes,
        vec![always(DepartureKind::IntoCount)],
    ));
    assert_eq!(shared_always.normal, Owner::Counted);
    let shared_later = decide(&site(
        Escape::Escapes,
        vec![from_statement(DepartureKind::IntoCount)],
    ));
    assert_eq!(shared_later.normal, Owner::Frame);
}

fn departure_kinds() -> Vec<DepartureKind<&'static str>> {
    let mut kinds = vec![
        DepartureKind::Launch,
        DepartureKind::OwnParam,
        DepartureKind::Container,
        DepartureKind::Field,
        DepartureKind::HandedOn,
        DepartureKind::Dropped,
        DepartureKind::Counted,
        DepartureKind::IntoCount,
        DepartureKind::Join { join: JOIN },
    ];
    kinds.extend(ALL_LEAKS.map(|reason| DepartureKind::Leaks { reason }));
    kinds
}

fn departure_alphabet() -> Vec<Dep> {
    departure_kinds()
        .into_iter()
        .flat_map(|kind| {
            [
                always(kind.clone()),
                conditional(kind.clone()),
                from_statement(kind),
            ]
        })
        .collect()
}

/// The owner an exclusive branch names, written out independently of the rule
/// table: every transfer leaves the frame flag-guarded, every other kind names
/// itself.
fn arm_key(kind: &DepartureKind<&'static str>) -> String {
    match kind {
        DepartureKind::Launch
        | DepartureKind::OwnParam
        | DepartureKind::Container
        | DepartureKind::Field
        | DepartureKind::HandedOn
        | DepartureKind::Dropped
        | DepartureKind::IntoCount => "flagged".to_string(),
        DepartureKind::Counted | DepartureKind::Join { .. } | DepartureKind::Leaks { .. } => {
            format!("{kind:?}")
        }
    }
}

/// One departure shape and whether the rule table must refuse it, for a value
/// that does not escape (an escaping one is refused on top when nothing departs).
struct Shape {
    departures: Departures<&'static str, &'static str>,
    two_rules: bool,
    departs: bool,
    /// The frame owns the value until the one departure, which starts at a
    /// statement.
    frame_until_departure: bool,
}

/// A transfer that starts at a statement leaves the frame the owner until it;
/// a count, a join and a declared leak answer by what they are.
fn frame_until_departure(departure: &Dep) -> bool {
    let transfers = !matches!(
        departure.kind,
        DepartureKind::Counted | DepartureKind::Join { .. } | DepartureKind::Leaks { .. }
    );
    transfers && departure.reach == DepartureReach::FromStatement
}

fn departure_shapes() -> Vec<Shape> {
    let alphabet = departure_alphabet();
    let mut shapes = vec![Shape {
        departures: Departures::None,
        two_rules: false,
        departs: false,
        frame_until_departure: false,
    }];
    for first in &alphabet {
        shapes.push(Shape {
            departures: Departures::One(first.clone()),
            two_rules: false,
            departs: true,
            frame_until_departure: frame_until_departure(first),
        });
        for second in &alphabet {
            shapes.push(Shape {
                departures: Departures::Stacked(vec![first.clone(), second.clone()]),
                two_rules: true,
                departs: true,
                frame_until_departure: false,
            });
        }
    }
    let kinds = departure_kinds();
    for first in &kinds {
        for second in &kinds {
            shapes.push(Shape {
                departures: Departures::Exclusive {
                    flag: FLAG,
                    arms: vec![first.clone(), second.clone()],
                },
                two_rules: arm_key(first) != arm_key(second),
                departs: true,
                frame_until_departure: false,
            });
        }
    }
    shapes
}

/// The field sets a constructor can name: none, and one.
fn sole_field_sets() -> [Vec<u32>; 2] {
    [vec![], vec![3]]
}

fn constructors() -> Vec<ConstructorRaising<u32>> {
    let mut receivers = vec![Retention::Contained, Retention::Unread];
    receivers.extend(ALL_KEPT_AT.map(|at| Retention::Kept { at }));
    let mut all = vec![ConstructorRaising::CannotRaise];
    for receiver in receivers {
        for sole_fields in sole_field_sets() {
            all.push(ConstructorRaising::MayRaise {
                receiver,
                sole_fields,
            });
        }
    }
    all
}

#[test]
fn test_decide_every_enumerated_site_shape_yields_one_owner() {
    let escapes = [Escape::Confined, Escape::OutlivesItsSlot, Escape::Escapes];
    let shapes = departure_shapes();
    let mut inspected = 0usize;
    let mut unproven = 0usize;
    for escape in escapes {
        for constructor in constructors() {
            for shape in &shapes {
                let facts = SiteFacts {
                    escape,
                    constructor: constructor.clone(),
                    departures: shape.departures.clone(),
                };
                let d = decide(&facts);
                inspected += 1;

                let refused = match (shape.departs, escape) {
                    (false, Escape::Escapes) => true,
                    (false, _) => false,
                    (true, _) => shape.two_rules,
                };
                assert_eq!(d.normal.is_unproven(), refused, "{facts:?}");
                assert_eq!(
                    d.normal == Owner::Frame,
                    (!shape.departs && !refused) || shape.frame_until_departure,
                    "{facts:?}"
                );

                match &constructor {
                    ConstructorRaising::CannotRaise => assert_eq!(d.unwind, None),
                    ConstructorRaising::MayRaise {
                        receiver,
                        sole_fields,
                    } => {
                        let owner = d
                            .unwind
                            .clone()
                            .expect("a raising ctor has an unwind owner");
                        let releases = UnwindOwner::Allocation {
                            fields: sole_fields.clone(),
                        };
                        assert_eq!(owner == releases, *receiver == Retention::Contained);
                        assert_eq!(decide_unwind(&constructor), Some(owner));
                    }
                }
                unproven += usize::from(d.is_unproven());
            }
        }
    }
    assert!(inspected > 10_000, "the product must not be vacuous");
    assert!(unproven > 0 && unproven < inspected);
}

#[test]
fn test_decide_displaced_store_is_reclaimed_by_the_store() {
    let d = decide(&site(Escape::Displaced, vec![]));
    assert_eq!(d.normal, Owner::StoreReclaims);
    assert_eq!(d.unwind, None);
}

#[test]
fn test_decide_displaced_store_answers_its_departure_or_its_declared_leak() {
    let handed = decide(&site(
        Escape::Displaced,
        vec![always(DepartureKind::HandedOn)],
    ));
    assert_eq!(handed.normal, Owner::HandedOn);
    let leaked = decide(&site(
        Escape::Displaced,
        vec![always(DepartureKind::Leaks {
            reason: LeakReason::DisplacedValueShared,
        })],
    ));
    assert_eq!(
        leaked.normal,
        Owner::Leaked {
            reason: LeakReason::DisplacedValueShared
        }
    );
}

/// A displaced value is the store's to release exactly when nothing departs
/// with it, and the same two departures that refuse an allocation refuse it.
#[test]
fn test_decide_every_displaced_shape_yields_one_owner() {
    let shapes = departure_shapes();
    for shape in &shapes {
        let facts: Facts = SiteFacts {
            escape: Escape::Displaced,
            constructor: ConstructorRaising::CannotRaise,
            departures: shape.departures.clone(),
        };
        let d = decide(&facts);
        assert_eq!(d.normal.is_unproven(), shape.departs && shape.two_rules);
        assert_eq!(
            d.normal == Owner::StoreReclaims,
            !shape.departs,
            "{facts:?}"
        );
    }
    assert!(shapes.len() > 20, "the product must not be vacuous");
}

#[test]
fn test_decide_held_by_tier_answers_the_tier_whatever_departs() {
    for tier in [ReclaimingTier::FrameSlot, ReclaimingTier::ArenaRewind] {
        let escape = Escape::HeldByTier { tier };
        for departures in [
            vec![],
            vec![always(DepartureKind::Container)],
            vec![always(DepartureKind::Field), always(DepartureKind::Launch)],
        ] {
            let d = decide(&site(escape, departures));
            assert_eq!(d.normal, Owner::TierReclaims { tier });
        }
    }
}
