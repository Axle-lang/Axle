//! Tests of the count rule. The first ones replay every combination of facts against a
//! counter that is raised and lowered for real, so the rule is held to what it stands for
//! and not to a copy of its own table.

use super::*;

const ORIGINS: [CountOrigin; 3] = [
    CountOrigin::CameWithTheValue,
    CountOrigin::RaisedForTheName,
    CountOrigin::NotRaised,
];
const PAIRS: [CountPair; 2] = [CountPair::Standing, CountPair::Dropped];
const TAKERS: [CountTaker; 2] = [CountTaker::Nobody, CountTaker::Transition];

fn every_fact() -> impl Iterator<Item = CountFacts> {
    ORIGINS.into_iter().flat_map(|origin| {
        PAIRS.into_iter().flat_map(move |pair| {
            TAKERS.into_iter().map(move |taker| CountFacts {
                origin,
                pair,
                taker,
            })
        })
    })
}

/// The counts the name brings to the object: what arrived with the value, and the raise
/// unless it was dropped.
fn taken(facts: CountFacts) -> i32 {
    match (facts.origin, facts.pair) {
        (CountOrigin::CameWithTheValue, _) => 1,
        (CountOrigin::RaisedForTheName, CountPair::Standing) => 1,
        (CountOrigin::RaisedForTheName, CountPair::Dropped) => 0,
        (CountOrigin::NotRaised, _) => 0,
    }
}

/// The counts that leave the object: the transition's, then the one the verdict gives back.
fn given(facts: CountFacts, verdict: CountVerdict) -> i32 {
    let by_the_transition = i32::from(facts.taker == CountTaker::Transition);
    let by_the_scope = i32::from(verdict == CountVerdict::GivesBack);
    by_the_transition + by_the_scope
}

/// A verdict that is not a refusal leaves the object with the count it had before the name.
#[test]
fn test_count_settle_every_accepted_answer_balances() {
    for facts in every_fact() {
        let verdict = facts.settle();
        if let CountVerdict::Refused(_) = verdict {
            continue;
        }
        assert_eq!(
            taken(facts),
            given(facts, verdict),
            "{facts:?} → {verdict:?}"
        );
    }
}

/// A refusal is not caution: no answer at all would balance those facts. The one exception is
/// refused for what it says, not for its arithmetic ([`hands_on_a_dropped_pair`]).
#[test]
fn test_count_settle_refuses_what_no_answer_balances_or_a_dropped_pair_handed_on() {
    let answers = [CountVerdict::GivesBack, CountVerdict::OwesNothing];
    for facts in every_fact() {
        let CountVerdict::Refused(why) = facts.settle() else {
            assert!(!hands_on_a_dropped_pair(facts), "{facts:?} was accepted");
            continue;
        };
        if hands_on_a_dropped_pair(facts) {
            continue;
        }
        // A dropped pair forbids the return, so only `OwesNothing` is left to it.
        let possible = answers.into_iter().filter(|answer| {
            facts.pair == CountPair::Standing || *answer == CountVerdict::OwesNothing
        });
        let balancing = possible.filter(|answer| taken(facts) == given(facts, *answer));
        assert_eq!(
            balancing.count(),
            0,
            "{facts:?} was refused as {why:?}, yet an answer balances it"
        );
    }
}

/// A dropped pair says the name is read once and never handed on; a transition hands it on.
/// The two are refused together even where the arithmetic happens to fall right.
fn hands_on_a_dropped_pair(facts: CountFacts) -> bool {
    facts.pair == CountPair::Dropped && facts.taker == CountTaker::Transition
}

/// A refusal never gives a count back: the object stays, nothing dangles.
#[test]
fn test_count_settle_names_each_contradiction() {
    let dropped = CountFacts {
        origin: CountOrigin::CameWithTheValue,
        pair: CountPair::Dropped,
        taker: CountTaker::Nobody,
    };
    assert_eq!(
        dropped.settle(),
        CountVerdict::Refused(CountRefusal::DroppedWithoutARaise)
    );
    for pair in PAIRS {
        let consumed = CountFacts {
            origin: CountOrigin::NotRaised,
            pair,
            taker: CountTaker::Transition,
        };
        assert_eq!(
            consumed.settle(),
            CountVerdict::Refused(CountRefusal::ConsumedWithoutACount)
        );
    }
}

const MADE: CountFacts = CountFacts {
    origin: CountOrigin::CameWithTheValue,
    pair: CountPair::Standing,
    taker: CountTaker::Nobody,
};
const CONSUMED: CountFacts = CountFacts {
    taker: CountTaker::Transition,
    ..MADE
};

/// A copied body settles its names again: the same answer changes nothing.
#[test]
fn test_count_table_same_answer_twice_is_accepted() {
    let mut table = CountTable::default();
    assert_eq!(table.settle("p", MADE), CountVerdict::GivesBack);
    assert_eq!(table.settle("p", MADE), CountVerdict::GivesBack);
    let residue = table.close(["p"]);
    assert!(residue.missing.is_empty() && residue.refused.is_empty());
}

/// Two answers for one name: refused from then on, even when the first one comes back.
#[test]
fn test_count_table_two_answers_stay_refused() {
    let refused = CountVerdict::Refused(CountRefusal::SettledTwice);
    let mut table = CountTable::default();
    let _ = table.settle("p", MADE);
    assert_eq!(table.settle("p", CONSUMED), refused);
    assert_eq!(table.settle("p", MADE), refused);
    assert_eq!(table.settle("q", MADE), CountVerdict::GivesBack);
    let residue = table.close(["p", "q"]);
    assert_eq!(residue.refused, [("p", CountRefusal::SettledTwice)]);
}

/// A name nobody asked about is reported in the order the body declares it, and a name
/// settled without being declared is no fault.
#[test]
fn test_count_table_close_lists_the_names_left_open() {
    let mut table = CountTable::default();
    let _ = table.settle("binder", MADE);
    let _ = table.settle("q", CONSUMED);
    let residue = table.close(["r", "q", "a"]);
    assert_eq!(residue.missing, ["r", "a"]);
    assert!(residue.refused.is_empty());
}

#[test]
fn test_count_table_close_of_an_empty_body_is_empty() {
    let residue = CountTable::<u32>::default().close([]);
    assert!(residue.missing.is_empty() && residue.refused.is_empty());
}
