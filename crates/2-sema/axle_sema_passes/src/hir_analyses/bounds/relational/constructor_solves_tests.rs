//! A constructor is solved once per class, and that one solve answers the
//! inference and every round of the class-invariant verification.
//!
//! Driven through the real front-end: the solve reads the body sema produces,
//! so a hand-built constructor would only prove agreement with a model of it.

use axle_hir_core::positions::FieldIndex;

use crate::hir_analyses::relational::{
    constructor_field_relations, constructor_verdicts, verified_class_edges, ExitVerdict, Term,
};
use crate::tests::analyze_code;

const CAP: Term = Term::Field(FieldIndex::new(0));
const MASK: Term = Term::Field(FieldIndex::new(1));
/// A field index `Ring` does not declare.
const UNDECLARED: Term = Term::Field(FieldIndex::new(7));

/// `mask == cap - 1`, established by the constructor and broken by nothing.
const RING: &str = r#"
class Ring {
    cap : i64;
    mask : i64;
    Ring(n : i64) {
        self.cap = n;
        self.mask = n - 1;
    }
    pub fn peek(mut self) : i64 {
        return self.cap;
    }
}
fn main() : i32 {
    var r : Ring = new Ring(8);
    return r.peek() as i32;
}
"#;

/// Two rebinding methods beside the constructor: the verification runs a second
/// round once `bump` withdraws `mask == cap - 1`, and the constructor is asked
/// again in it.
const RING_WITH_A_BREAKING_METHOD: &str = r#"
class Ring {
    cap : i64;
    mask : i64;
    Ring(n : i64) {
        self.cap = n;
        self.mask = n - 1;
    }
    pub fn bump(mut self) : i64 {
        self.cap = self.cap + 1;
        return self.cap;
    }
    pub fn reset(mut self, n : i64) : void {
        self.cap = n;
        self.mask = n - 1;
    }
}
fn main() : i32 {
    var r : Ring = new Ring(8);
    r.reset(16);
    return r.bump() as i32;
}
"#;

/// A class with no constructor body to read.
const NO_CONSTRUCTOR: &str = r#"
fn main() : i32 {
    return 0;
}
"#;

/// The edges asked of `Ring`'s constructor, with the verdict each must get.
fn ring_edges() -> Vec<((Term, Term, i128), ExitVerdict)> {
    vec![
        ((MASK, CAP, -1), ExitVerdict::Held),
        ((CAP, MASK, 1), ExitVerdict::Held),
        ((MASK, CAP, 0), ExitVerdict::Held),
        ((MASK, CAP, -2), ExitVerdict::NotCarried { proven: -1 }),
        ((CAP, MASK, 0), ExitVerdict::NotCarried { proven: 1 }),
        ((UNDECLARED, CAP, 0), ExitVerdict::TermNotNamed),
        ((CAP, UNDECLARED, 0), ExitVerdict::TermNotNamed),
    ]
}

#[test]
fn test_constructor_solves_first_ask_gives_each_edge_its_verdict() {
    let program = analyze_code(RING).expect("the ring compiles");
    let (edges, expected): (Vec<_>, Vec<_>) = ring_edges().into_iter().unzip();
    let verdicts = constructor_verdicts(&program, "Ring", &edges).expect("the constructor solves");
    assert_eq!(verdicts.first_ask, expected);
}

#[test]
fn test_constructor_solves_second_ask_repeats_the_first() {
    let program = analyze_code(RING).expect("the ring compiles");
    let (edges, _): (Vec<_>, Vec<_>) = ring_edges().into_iter().unzip();
    let verdicts = constructor_verdicts(&program, "Ring", &edges).expect("the constructor solves");
    assert_eq!(verdicts.second_ask, verdicts.first_ask);
}

#[test]
fn test_constructor_solves_reused_solve_matches_a_solve_of_its_own() {
    for source in [RING, RING_WITH_A_BREAKING_METHOD] {
        let program = analyze_code(source).expect("the ring compiles");
        let (edges, _): (Vec<_>, Vec<_>) = ring_edges().into_iter().unzip();
        let verdicts =
            constructor_verdicts(&program, "Ring", &edges).expect("the constructor solves");
        assert_eq!(verdicts.first_ask, verdicts.solved_alone);
        assert_eq!(verdicts.second_ask, verdicts.solved_alone);
    }
}

#[test]
fn test_constructor_solves_of_a_missing_class_is_none() {
    let program = analyze_code(NO_CONSTRUCTOR).expect("the program compiles");
    assert!(constructor_verdicts(&program, "Ring", &[(MASK, CAP, -1)]).is_none());
}

#[test]
fn test_constructor_field_relations_hold_both_halves_of_the_equality() {
    let program = analyze_code(RING).expect("the ring compiles");
    let relations = constructor_field_relations(&program, "Ring");
    assert!(relations.contains(&(MASK, CAP, -1)), "{relations:?}");
    assert!(relations.contains(&(CAP, MASK, 1)), "{relations:?}");
}

#[test]
fn test_constructor_field_relations_name_only_declared_fields() {
    let program = analyze_code(RING).expect("the ring compiles");
    let relations = constructor_field_relations(&program, "Ring");
    let endpoints = [CAP, MASK, Term::Zero];
    assert!(
        relations
            .iter()
            .all(|(hi, lo, _)| endpoints.contains(hi) && endpoints.contains(lo)),
        "{relations:?}"
    );
}

#[test]
fn test_constructor_field_relations_of_a_missing_class_are_empty() {
    let program = analyze_code(NO_CONSTRUCTOR).expect("the program compiles");
    assert!(constructor_field_relations(&program, "Ring").is_empty());
}

/// The verification still withdraws what a method breaks when the constructor
/// answers every round from one solve: `bump` raises `cap` alone, so
/// `cap <= mask + 1` no longer holds at its exit.
#[test]
fn test_class_invariant_multi_round_verification_drops_the_broken_relation() {
    let program = analyze_code(RING_WITH_A_BREAKING_METHOD).expect("the ring compiles");
    let verified = verified_class_edges(&program);
    assert!(!verified.contains(&(CAP, MASK, 1)), "{verified:?}");
}

#[test]
fn test_class_invariant_single_round_verification_keeps_both_halves() {
    let program = analyze_code(RING).expect("the ring compiles");
    let verified = verified_class_edges(&program);
    assert!(verified.contains(&(MASK, CAP, -1)), "{verified:?}");
    assert!(verified.contains(&(CAP, MASK, 1)), "{verified:?}");
}
