//! Tests of the decision layer: the fixpoint, the rule table, the table's
//! floor and the two-way field check.

use super::*;
use crate::ownership::Closed;

type Facts = SiteFacts<&'static str, &'static str>;
type Owner = ReleaseOwner<&'static str, &'static str>;
type Dep = Departure<&'static str, &'static str>;

const FLAG: &str = "moved_in_branch";
const JOIN: &str = "worker_join";

const ALL_KEPT_AT: [KeptAt; 10] = [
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
];

const ALL_LEAKS: [LeakReason; 5] = [
    LeakReason::ReceiverParked,
    LeakReason::ReceiverUnread,
    LeakReason::OpenTraitSlot,
    LeakReason::NativeOwned,
    LeakReason::HandleAbandoned,
];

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
fn test_retention_table_unread_function_answers_unread() {
    let mut walk = graph(&[], &[(1, 2)]);
    walk.unreadable.push(2);
    let table = RetentionTable::solve([1, 2], &walk).expect("converges");
    assert_eq!(table.get(&2), Retention::Unread);
    assert_eq!(table.get(&1), Retention::Unread);
    assert_eq!(table.get(&99), Retention::Unread);
}

// ---- decide ----------------------------------------------------------------

fn site(escape: Escape, departures: Vec<Dep>) -> Facts {
    SiteFacts {
        escape,
        constructor: ConstructorRaising::CannotRaise,
        departures,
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

fn raising(receiver: Retention) -> Facts {
    SiteFacts {
        escape: Escape::Confined,
        constructor: ConstructorRaising::MayRaise { receiver },
        departures: Vec::new(),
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

#[test]
fn test_decide_raising_ctor_contained_unwind_owner_set() {
    assert_eq!(
        decide(&raising(Retention::Contained)).unwind,
        Some(Owner::Unwind)
    );
}

#[test]
fn test_decide_raising_ctor_parked_unwind_leaked_receiver_parked() {
    let kept = Retention::Kept { at: KeptAt::Field };
    assert_eq!(
        decide(&raising(kept)).unwind,
        Some(Owner::Leaked {
            reason: LeakReason::ReceiverParked
        })
    );
}

#[test]
fn test_decide_raising_ctor_unread_unwind_leaked() {
    assert_eq!(
        decide(&raising(Retention::Unread)).unwind,
        Some(Owner::Leaked {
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

fn departure_alphabet() -> Vec<Dep> {
    let mut kinds = vec![
        DepartureKind::Launch,
        DepartureKind::OwnParam,
        DepartureKind::Container,
        DepartureKind::Field,
        DepartureKind::Counted,
        DepartureKind::Join { join: JOIN },
    ];
    kinds.extend(ALL_LEAKS.map(|reason| DepartureKind::Leaks { reason }));
    kinds
        .into_iter()
        .flat_map(|kind| [always(kind.clone()), conditional(kind)])
        .collect()
}

fn departure_shapes() -> Vec<Vec<Dep>> {
    let alphabet = departure_alphabet();
    let mut shapes = vec![Vec::new()];
    for first in &alphabet {
        shapes.push(vec![first.clone()]);
        for second in &alphabet {
            shapes.push(vec![first.clone(), second.clone()]);
        }
    }
    shapes
}

fn constructors() -> Vec<ConstructorRaising> {
    let mut all = vec![
        ConstructorRaising::CannotRaise,
        ConstructorRaising::MayRaise {
            receiver: Retention::Contained,
        },
        ConstructorRaising::MayRaise {
            receiver: Retention::Unread,
        },
    ];
    all.extend(ALL_KEPT_AT.map(|at| ConstructorRaising::MayRaise {
        receiver: Retention::Kept { at },
    }));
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
            for departures in &shapes {
                let facts = SiteFacts {
                    escape,
                    constructor,
                    departures: departures.clone(),
                };
                let d = decide(&facts);
                inspected += 1;

                let refused = match (departures.len(), escape) {
                    (0, Escape::Escapes) => true,
                    (0, _) | (1, _) => false,
                    (_, _) => true,
                };
                assert_eq!(d.normal.is_unproven(), refused, "{facts:?}");
                assert_eq!(d.normal == Owner::Frame, departures.is_empty() && !refused);
                assert!(
                    !matches!(d.normal, Owner::Unwind),
                    "the raising-path owner never answers the normal path"
                );

                match constructor {
                    ConstructorRaising::CannotRaise => assert_eq!(d.unwind, None),
                    ConstructorRaising::MayRaise { receiver } => {
                        let owner = d
                            .unwind
                            .as_ref()
                            .expect("a raising ctor has an unwind owner");
                        assert!(!owner.is_unproven(), "unwind never refuses");
                        assert_eq!(*owner == Owner::Unwind, receiver == Retention::Contained);
                    }
                }
                unproven += usize::from(d.is_unproven());
            }
        }
    }
    assert!(inspected > 10_000, "the product must not be vacuous");
    assert!(unproven > 0 && unproven < inspected);
}

// ---- decision table --------------------------------------------------------

#[test]
fn test_decision_table_second_filing_held() {
    let mut table: DecisionTable<u32, &str, &str> = DecisionTable::new();
    let first = decide(&site(Escape::Confined, vec![]));
    let second = decide(&site(Escape::Escapes, vec![always(DepartureKind::Launch)]));
    assert_eq!(table.file(7, first.clone()), Filed::Accepted);
    assert_eq!(table.file(7, second), Filed::Held);
    assert_eq!(table.get(&7), Some(&first));
}

#[test]
fn test_decision_table_close_lists_unproven_and_missing() {
    let mut table: DecisionTable<u32, &str, &str> = DecisionTable::new();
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

#[test]
fn test_decision_table_close_unproven_unwind_alone_is_listed() {
    let mut table: DecisionTable<u32, &str, &str> = DecisionTable::new();
    let decision = Decision {
        normal: Owner::Frame,
        unwind: Some(Owner::Unproven {
            reason: Refusal::NoRuleClaimed,
        }),
    };
    assert_eq!(table.file(5, decision), Filed::Accepted);
    assert_eq!(table.close([5]).unproven(), &[5]);
}

// ---- field claims ----------------------------------------------------------

fn claims(pairs: &[(&'static str, u32)]) -> FieldClaims<&'static str, u32> {
    let mut claims = FieldClaims::new();
    for (class, field) in pairs {
        claims.claim(*class, *field);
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
