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
