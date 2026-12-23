//! The decision table's floor: one filing per site, every site filed.

use super::rules::{always, site};
use super::*;
use crate::Closed;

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

/// A decision filed on both sides keeps the one filed here, and a site only the
/// other table decided is no longer missing.
#[test]
fn test_adopt_missing_takes_new_sites_and_keeps_its_own() {
    let mut table: DecisionTable<u32, &str, &str, u32> = DecisionTable::new();
    let mut others = DecisionTable::new();
    let own = decide(&site(Escape::Confined, vec![]));
    let other = decide(&site(Escape::Escapes, vec![always(DepartureKind::Launch)]));
    assert_eq!(table.file(1, own.clone()), Filed::Accepted);
    assert_eq!(others.file(1, other.clone()), Filed::Accepted);
    assert_eq!(others.file(2, other.clone()), Filed::Accepted);

    table.adopt_missing(others);

    assert_eq!(table.get(&1), Some(&own));
    assert_eq!(table.get(&2), Some(&other));
}
