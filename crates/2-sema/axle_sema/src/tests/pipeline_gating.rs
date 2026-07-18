//! Pipeline gating — the post-blocking-check phases (optimise / analyse /
//! invariant asserts) run only when no error was reported. Verified two
//! ways: the success path leaves every post-check analysis bit set, and a
//! program with a blocking error is rejected cleanly without running (or
//! crashing on) those phases.

use super::analyze_code;

/// Success path: a valid program returns `Ok` and every post-check analysis
/// has run (its `analyses_run` bit is set). Guards that the post-check gate
/// never skips an analysis on a clean program.
#[test]
fn test_pipeline_clean_program_runs_all_post_check_analyses() {
    let prog = analyze_code(
        "fn add(a : i32, b : i32) : i32 { return a + b; } \
         fn main() : void { let x : i32 = add(1, 2); }",
    )
    .expect("valid program must analyze to Ok");

    let ar = prog.analyses_run;
    // A representative spread of post-check analyses (run_analyses) — if the
    // gate wrongly skipped them on success, these would be false.
    assert!(
        ar.alloc_routing,
        "alloc_routing must run on the success path"
    );
    assert!(
        ar.index_signedness,
        "index_signedness must run on the success path"
    );
    assert!(
        ar.inline_decision,
        "inline_decision must run on the success path"
    );
    assert!(
        ar.subclass_closure,
        "subclass_closure must run on the success path"
    );
    assert!(ar.call_effects, "call_effects must run on the success path");
    assert!(ar.may_throw, "may_throw must run on the success path");
    // Pre-gate analyses stay set too.
    assert!(
        ar.returns_owned_string,
        "returns_owned_string runs before the gate"
    );
    assert!(
        ar.ffi_string_ownership,
        "ffi_string_ownership runs before the gate"
    );
}

/// Error path: a blocking type error (string subtraction) is reported after
/// lowering succeeds. The pipeline must return `Err` and must not run — nor
/// crash on — the post-check phases / debug invariant asserts on the
/// rejected HIR. Reaching the assertion below (no panic in a debug test run)
/// is itself the coverage.
#[test]
fn test_pipeline_blocking_error_skips_post_check_without_panic() {
    let result = analyze_code("fn main() : void { let x = \"hello\" - \"world\"; }");
    assert!(
        result.is_err(),
        "string subtraction must be rejected by a blocking check"
    );
}
