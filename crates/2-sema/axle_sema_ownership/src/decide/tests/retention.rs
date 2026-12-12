//! The retention fixpoint: what a function keeps of its input.

use super::*;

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

/// A walk that answers each question differently from the last time it was
/// asked: contained, then unread, then each place in turn, then contained again.
/// No walk the program supplies is this erratic, which is the point: it is the
/// worst a caller can do to the solve.
struct Fickle {
    asked: std::cell::Cell<usize>,
}

impl CaptureWalk<u32> for Fickle {
    fn capture(&self, _: &u32, _: &RetentionTable<u32>) -> Retention {
        const ANSWERS: [Retention; 4] = [
            Retention::Contained,
            Retention::Unread,
            Retention::Kept { at: KeptAt::Field },
            Retention::Kept { at: KeptAt::Launch },
        ];
        let asked = self.asked.get();
        self.asked.set(asked + 1);
        ANSWERS[asked % ANSWERS.len()]
    }
}

/// The solve converges whatever the walk answers: a verdict only climbs the
/// severity order and keeps the first place it was found kept, so each function
/// moves at most twice and the moving rounds fit the round cap. The refusal is
/// therefore never returned, which is what lets a caller treat it as an
/// invariant rather than as an answer to act on.
#[test]
fn test_retention_table_converges_under_a_walk_that_changes_its_answer() {
    const FUNCTIONS: u32 = 7;
    let walk = Fickle {
        asked: std::cell::Cell::new(0),
    };
    let table = RetentionTable::solve(0..FUNCTIONS, &walk)
        .expect("a verdict only climbs, so no walk can keep the solve moving");
    assert!(table
        .iter()
        .all(|(_, retention)| matches!(retention, Retention::Kept { .. })));
}
