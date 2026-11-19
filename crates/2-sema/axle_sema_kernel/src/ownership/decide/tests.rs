//! Tests of the decision layer: the fixpoint, the rule table, the table's
//! floor and the two-way field check.

use super::*;
use crate::ownership::Closed;

type Facts = SiteFacts<&'static str, &'static str, u32>;
type Owner = ReleaseOwner<&'static str, &'static str>;
type Dep = Departure<&'static str, &'static str>;

const FLAG: &str = "moved_in_branch";
const JOIN: &str = "worker_join";

const ALL_KEPT_AT: [KeptAt; 11] = [
    KeptAt::Field,
    KeptAt::Element,
    KeptAt::Global,
    KeptAt::Closure,
    KeptAt::Launch,
    KeptAt::Returned,
    KeptAt::Thrown,
    KeptAt::Callee,
    KeptAt::CoroutineFrame,
    KeptAt::Container,
    KeptAt::Unmodelled,
];

const ALL_LEAKS: [LeakReason; 10] = [
    LeakReason::ReceiverParked,
    LeakReason::ReceiverUnread,
    LeakReason::OpenTraitSlot,
    LeakReason::EscapeUnproven,
    LeakReason::NativeOwned,
    LeakReason::HandleAbandoned,
    LeakReason::DisplacedValueShared,
    LeakReason::DisplacedStoreUnplaced,
    LeakReason::FieldWrittenOffSpine,
    LeakReason::DisplacedOwnerUnproven,
];

/// Breaks the build when `LeakReason` gains a variant [`ALL_LEAKS`] does not
/// list: the combination tests would otherwise never enter it.
#[allow(dead_code)]
fn all_leaks_is_exhaustive(reason: LeakReason) {
    match reason {
        LeakReason::ReceiverParked
        | LeakReason::ReceiverUnread
        | LeakReason::OpenTraitSlot
        | LeakReason::EscapeUnproven
        | LeakReason::NativeOwned
        | LeakReason::HandleAbandoned
        | LeakReason::DisplacedValueShared
        | LeakReason::DisplacedStoreUnplaced
        | LeakReason::FieldWrittenOffSpine
        | LeakReason::DisplacedOwnerUnproven => {}
    }
}

// ---- retention fixpoint ----------------------------------------------------

/// Each function names the functions it hands its input to, and whether its
/// own body parks the input.
struct Graph {
    parks: Vec<u32>,
    unreadable: Vec<u32>,
    hands_to: Vec<(u32, u32)>,
}

impl CaptureWalk<u32> for Graph {
    fn capture(&self, function: &u32, current: &RetentionTable<u32>) -> Retention {
        if self.unreadable.contains(function) {
            return Retention::Unread;
        }
        if self.parks.contains(function) {
            return Retention::Kept { at: KeptAt::Field };
        }
        let mut verdict = Retention::Contained;
        for (from, to) in &self.hands_to {
            if from == function {
                verdict = verdict.worst(match current.get(to) {
                    Retention::Contained => Retention::Contained,
                    Retention::Kept { .. } => Retention::Kept { at: KeptAt::Callee },
                    Retention::Unread => Retention::Unread,
                });
            }
        }
        verdict
    }
}

fn graph(parks: &[u32], hands_to: &[(u32, u32)]) -> Graph {
    Graph {
        parks: parks.to_vec(),
        unreadable: Vec::new(),
        hands_to: hands_to.to_vec(),
    }
}

#[test]
fn test_retention_table_no_base_chain_contained_stays_contained() {
    let table = RetentionTable::solve([1, 2], &graph(&[], &[])).expect("converges");
    assert_eq!(table.get(&1), Retention::Contained);
    assert_eq!(table.get(&2), Retention::Contained);
}

#[test]
fn test_retention_table_base_parks_derived_parked() {
    let walk = graph(&[1], &[(2, 1), (3, 2)]);
    let table = RetentionTable::solve([3, 2, 1], &walk).expect("converges");
    assert_eq!(table.get(&1), Retention::Kept { at: KeptAt::Field });
    assert_eq!(table.get(&2), Retention::Kept { at: KeptAt::Callee });
    assert_eq!(table.get(&3), Retention::Kept { at: KeptAt::Callee });
}

#[test]
fn test_retention_table_cycle_in_chain_terminates_contained() {
    let walk = graph(&[], &[(1, 2), (2, 3), (3, 1)]);
    let table = RetentionTable::solve([1, 2, 3], &walk).expect("converges");
    assert!(table.iter().all(|(_, r)| r == Retention::Contained));
}

#[test]
fn test_retention_default_claims_nothing() {
    assert_eq!(Retention::default(), Retention::Unread);
}

#[test]
fn test_retention_table_unread_function_answers_unread() {
    let mut walk = graph(&[], &[(1, 2)]);
    walk.unreadable.push(2);
    let table = RetentionTable::solve([1, 2], &walk).expect("converges");
    assert_eq!(table.get(&2), Retention::Unread);
    assert_eq!(table.get(&1), Retention::Unread);
    assert_eq!(table.get(&99), Retention::Unread);
}

// ---- decide ----------------------------------------------------------------

/// The departures of one path, in the shape an adapter states them.
fn on_one_path(departures: Vec<Dep>) -> Departures<&'static str, &'static str> {
    match departures.len() {
        0 => Departures::None,
        1 => Departures::One(departures.into_iter().next().expect("one departure")),
        _ => Departures::Stacked(departures),
    }
}

fn site(escape: Escape, departures: Vec<Dep>) -> Facts {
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

fn always(kind: DepartureKind<&'static str>) -> Dep {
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

fn departure_kinds() -> Vec<DepartureKind<&'static str>> {
    let mut kinds = vec![
        DepartureKind::Launch,
        DepartureKind::OwnParam,
        DepartureKind::Container,
        DepartureKind::Field,
        DepartureKind::HandedOn,
        DepartureKind::Counted,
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
        | DepartureKind::HandedOn => "flagged".to_string(),
        other => format!("{other:?}"),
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
fn test_decide_every_site_facts_combination_yields_one_owner() {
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

// ---- decision table --------------------------------------------------------

#[test]
fn test_decision_table_second_filing_held() {
    let mut table: DecisionTable<u32, &str, &str, u32> = DecisionTable::new();
    let first = decide(&site(Escape::Confined, vec![]));
    let second = decide(&site(Escape::Escapes, vec![always(DepartureKind::Launch)]));
    assert_eq!(table.file(7, first.clone()), Filed::Accepted);
    assert_eq!(table.file(7, second), Filed::Held);
    assert_eq!(table.get(&7), Some(&first));
}

#[test]
fn test_decision_table_close_lists_unproven_and_missing() {
    let mut table: DecisionTable<u32, &str, &str, u32> = DecisionTable::new();
    assert_eq!(
        table.file(1, decide(&site(Escape::Confined, vec![]))),
        Filed::Accepted
    );
    assert_eq!(
        table.file(2, decide(&site(Escape::Escapes, vec![]))),
        Filed::Accepted
    );
    let closed: Closed<u32> = table.close([1, 2, 3]);
    assert_eq!(closed.unproven(), &[2]);
    assert_eq!(closed.acquired(), &[3]);
    assert!(!closed.is_empty());
}

// ---- field claims ----------------------------------------------------------

fn claims(pairs: &[(&'static str, u32)]) -> FieldClaims<&'static str, u32> {
    let mut claims = FieldClaims::new();
    for (class, field) in pairs {
        claims.claim_field(*class, *field);
    }
    claims
}

#[test]
fn test_field_claims_claimed_not_sole_refused() {
    let check = claims(&[("A", 0), ("A", 1)]).verify(&claims(&[("A", 0)]));
    assert_eq!(
        check.claimed_not_sole,
        vec![FieldClaim {
            class: "A",
            field: 1
        }]
    );
    assert!(check.sole_not_torn_down.is_empty());
    assert!(!check.is_consistent());
}

#[test]
fn test_field_claims_sole_not_torn_down_refused() {
    let check = claims(&[("A", 0)]).verify(&claims(&[("A", 0), ("B", 2)]));
    assert_eq!(
        check.sole_not_torn_down,
        vec![FieldClaim {
            class: "B",
            field: 2
        }]
    );
    assert!(check.claimed_not_sole.is_empty());
    assert!(!check.is_consistent());
}

#[test]
fn test_field_claims_equal_sets_consistent() {
    let set = claims(&[("A", 0), ("B", 1)]);
    assert!(set.verify(&set.clone()).is_consistent());
    assert!(set.holds(&"A", &0));
    assert!(!set.holds(&"A", &1));
}
