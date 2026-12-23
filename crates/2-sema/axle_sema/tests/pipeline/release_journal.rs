//! What the decision journal says about a name whose type does not settle
//! whether its exit frees what it holds: applied and refused alike.

use axle_hir_core::stamp::Reason;
use axle_sema_decisions::{recorder, Blocker, Outcome, Subject};

use super::analyze_code;

const NODE: &str = "class Node { pub v : i32; constructor(v : i32) { self.v = v; } drop() {} }
fn made(v : i32) : Node { return new Node(v); }
";

/// The release outcomes filed while `NODE` and `source` are analysed.
fn release_outcomes(source: &str) -> Vec<Outcome> {
    let recording = recorder().expect("a fresh thread is not recording");
    analyze_code(&format!("{NODE}{source}")).expect("the fixture compiles");
    recording
        .take()
        .into_iter()
        .filter(|decision| decision.subject == Subject::NameRelease)
        .map(|decision| decision.outcome)
        .collect()
}

#[test]
fn test_release_journal_a_choice_of_new_objects_is_filed_as_released() {
    let outcomes =
        release_outcomes("fn f(c : i32) : i32 { let n = c > 0 ? made(1) : made(2); return n.v; }");
    assert!(outcomes.contains(&Outcome::Applied(Reason::EveryBranchYieldsAnOwnedObject)));
}

#[test]
fn test_release_journal_a_choice_of_two_owners_is_filed_with_its_flag() {
    let outcomes = release_outcomes(
        "fn f(c : i32, lent : Node) : i32 { let n = c > 0 ? lent : made(2); return n.v; }",
    );
    assert!(outcomes.contains(&Outcome::Applied(Reason::TheBranchTakenSaysWhoReleases)));
}

#[test]
fn test_release_journal_a_loan_beside_an_alias_is_filed_with_its_flag() {
    let outcomes = release_outcomes(
        "fn f(c : i32, mut lent : Node) : i32 {
    var n = made(1); let kept = n;
    if (c > 0) { n = lent; }
    return n.v + kept.v;
}",
    );
    assert!(outcomes.contains(&Outcome::Applied(Reason::TheBranchTakenSaysWhoReleases)));
}

#[test]
fn test_release_journal_a_loan_copied_after_its_store_is_filed_as_refused() {
    let outcomes = release_outcomes(
        "fn f(c : i32, mut lent : Node) : i32 {
    var n = made(1);
    if (c > 0) { n = lent; }
    let kept = n;
    return n.v + kept.v;
}",
    );
    assert!(outcomes.contains(&Outcome::Declined(Blocker::LoanNoFlagFollows)));
}
