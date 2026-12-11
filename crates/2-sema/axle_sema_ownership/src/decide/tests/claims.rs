//! The two-way field check between a destructor and the final solve.

use super::*;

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
