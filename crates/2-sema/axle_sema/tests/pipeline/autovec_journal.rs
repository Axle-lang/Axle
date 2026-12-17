//! What the decision journal says about a vectorised loop and a refused one:
//! the plan the rewrite built, and the premise a refused loop missed with the
//! remedy that names it. Compiled from source, journalled on this thread.

use axle_common::SimdCapabilities;

use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

use super::analyze_code;

/// The verdicts the vectoriser filed while `source` was analysed.
fn verdicts(source: &str) -> Vec<Decision> {
    let recording = recorder().expect("a fresh thread is not recording");
    analyze_code(source).expect("the fixture compiles");
    recording
        .take()
        .into_iter()
        .filter(|decision| decision.subject == Subject::Vectorisation)
        .collect()
}

/// The verdicts of an `update` whose one loop has `body`.
fn verdicts_of_body(body: &str) -> Vec<Decision> {
    verdicts(&format!(
        "fn update(mut d : i32[], a : i32[], b : i32[], n : i32, flag : bool) : void {{
    for (i of 0..n) {{ {body} }}
}}
"
    ))
}

/// The one refusal the body earns: its blocker and its detail.
fn refusal_of_body(body: &str) -> (Blocker, String) {
    let journal = verdicts_of_body(body);
    let declined: Vec<_> = journal
        .iter()
        .filter_map(|decision| match decision.outcome {
            Outcome::Declined(blocker) => Some((blocker, decision.detail.clone())),
            Outcome::Applied(_) | Outcome::PassChangedProgram => None,
        })
        .collect();
    let [only] = declined.as_slice() else {
        panic!("one refusal expected: {journal:?}");
    };
    only.clone()
}

/// The journal's account of the one loop `body` vectorises: the verdict is
/// asserted applied and unique before any word of it is read, so a loop that
/// stopped vectorising fails here and not by passing over an empty list.
fn applied_detail(body: &str) -> String {
    let applied: Vec<_> = verdicts_of_body(body)
        .into_iter()
        .filter(|decision| matches!(decision.outcome, Outcome::Applied(_)))
        .collect();
    let [only] = applied.as_slice() else {
        panic!("one applied verdict expected: {applied:?}");
    };
    only.detail.clone()
}

/// The masks an applied loop's account counts, `0` when it names none. The
/// count is the one number the account prints after `computed as`.
fn masks_in(detail: &str) -> usize {
    let Some((_, tail)) = detail.split_once(MASK_COUNT_ANCHOR) else {
        return 0;
    };
    let count = tail.split(' ').next().expect("a count follows");
    count.parse().expect("the count is a number")
}

/// The words of the account that introduce the number of masks, the only prose
/// the count is read from: the plan keeps it private to the rewrite.
const MASK_COUNT_ANCHOR: &str = "computed as ";

#[test]
fn test_journal_an_applied_loop_names_its_lanes_and_its_remainder() {
    let detail = applied_detail("d[i] = a[i] + b[i];");
    let lanes = SimdCapabilities::baseline().max_f32_lanes();
    assert!(detail.contains(&format!("of {lanes} lanes")), "{detail}");
    assert!(detail.contains("scalar residual"), "{detail}");
}

#[test]
fn test_journal_a_loop_without_a_mask_counts_no_masks() {
    assert_eq!(masks_in(&applied_detail("d[i] = a[i] + b[i];")), 0);
}

#[test]
fn test_journal_a_named_mask_is_counted_in_the_applied_loop() {
    let detail = applied_detail("let m = a[i] > b[i]; d[i] = m ? a[i] : b[i];");
    assert_eq!(masks_in(&detail), 1, "{detail}");
}

#[test]
fn test_journal_a_longer_chain_counts_more_masks_than_a_shorter_one() {
    let short = masks_in(&applied_detail("d[i] = a[i] > b[i] && b[i] > 0 ? 1 : 2;"));
    let long = masks_in(&applied_detail(
        "d[i] = a[i] > b[i] && b[i] > 0 && a[i] > 0 ? 1 : 2;",
    ));
    assert!(short > 0, "the shorter chain is counted");
    assert!(long > short, "{short} then {long}");
}

#[test]
fn test_journal_a_reassigned_flag_names_the_flag() {
    let (blocker, detail) =
        refusal_of_body("var m = a[i] > b[i]; m = b[i] > 0; d[i] = m ? a[i] : b[i];");
    assert_eq!(blocker, Blocker::FlagNotATest);
    assert!(detail.contains("reassigned"), "{detail}");
}

#[test]
fn test_journal_a_flag_bound_to_an_invariant_names_the_flag() {
    let (blocker, detail) = refusal_of_body("let m = flag; d[i] = m ? a[i] : b[i];");
    assert_eq!(blocker, Blocker::FlagNotATest);
    assert!(detail.contains("no comparison computes"), "{detail}");
}

#[test]
fn test_journal_a_right_clause_that_alone_reads_names_the_clause() {
    let (blocker, detail) = refusal_of_body("d[i] = a[i] > 0 && b[i] > 0 ? 1 : 2;");
    assert_eq!(blocker, Blocker::ClauseReadsPlaceNothingElseReads);
    assert!(detail.contains("right clause"), "{detail}");
}

#[test]
fn test_journal_a_named_right_clause_that_alone_reads_names_the_clause() {
    let (blocker, _) = refusal_of_body("let m = a[i] > 0 && b[i] > 0; d[i] = m ? 1 : 2;");
    assert_eq!(blocker, Blocker::ClauseReadsPlaceNothingElseReads);
}

#[test]
fn test_journal_a_mask_wider_than_the_values_it_selects_names_the_widths() {
    let journal = verdicts(
        "fn update(mut d : i32[], w : i64[], n : i32) : void {
    for (i of 0..n) { let m = w[i] > 0; d[i] = m ? 1 : 2; }
}
",
    );
    let refused: Vec<_> = journal
        .iter()
        .filter(|decision| matches!(decision.outcome, Outcome::Declined(_)))
        .collect();
    let [only] = refused.as_slice() else {
        panic!("one refusal expected: {journal:?}");
    };
    assert!(only.detail.contains("as wide as"), "{}", only.detail);
    assert!(
        only.detail.contains("selects between"),
        "the account names both sides of the comparison: {}",
        only.detail
    );
}

/// The remedy is what a reader acts on: each new blocker says what to write.
#[test]
fn test_journal_each_mask_blocker_carries_a_remedy_that_names_the_fix() {
    assert!(Blocker::FlagNotATest
        .what_would_unblock()
        .contains("comparison"));
    assert!(Blocker::MaskReadAsValue
        .what_would_unblock()
        .contains("condition"));
    assert!(Blocker::ClauseReadsPlaceNothingElseReads
        .what_would_unblock()
        .contains("left clause"));
}
