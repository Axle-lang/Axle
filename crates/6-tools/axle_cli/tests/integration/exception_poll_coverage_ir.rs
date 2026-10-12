//! IR-text guard: a call into a function whose exceptions are all caught where
//! it is written emits no failure check in **its** caller.
//!
//! `may_throw` propagates along the sites that let an exception out, not along
//! the plain call edges: a `try` that handles the whole `!` set of the call it
//! wraps leaves nothing for the enclosing function to answer for, so that
//! function is clean and its own callers pay no check.
//!
//! Both halves are asserted on one program. Inside the wrapper the check must
//! **stay** — it is the mechanism the `catch` dispatches on — while at the call
//! *into* the wrapper it must be gone. A guard asserting only the second would
//! pass on a compiler that emitted no check anywhere.
//!
//! Read on the **raw** module: the check is codegen's, and the `-O1` pipeline
//! would erase or duplicate it before the count meant anything.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, is_failure_check, workspace_root};

const FULLY_CAUGHT: &str = "tests/samples/compile_pass/exceptions/caught_call_marks_no_caller.axle";
const PARTLY_CAUGHT: &str =
    "tests/samples/compile_pass/exceptions/caught_call_of_one_error_marks_the_caller.axle";

/// The failure checks inside one function of the raw module — a probe of the
/// runtime slot, or the test of the tag a callee carrying the failure returns.
/// Which one a site asks is the transport's business; *whether* it asks is this
/// guard's, so both count (see [`is_failure_check`]).
fn checks_in(ir: &str, function: &str) -> usize {
    let mut inside = false;
    let mut checks = 0;
    for line in ir.lines() {
        if line.starts_with("define ") {
            inside = line.contains(&format!("@{function}("));
        } else if inside && is_failure_check(line) {
            checks += 1;
        }
    }
    checks
}

fn raw(sample: &str) -> String {
    emit_ir_raw(&workspace_root().join(sample), OptLevel::O1)
        .unwrap_or_else(|e| panic!("raw emit {sample}: {e}"))
}

#[test]
fn a_fully_caught_call_leaves_the_caller_check_free() {
    let ir = raw(FULLY_CAUGHT);
    assert_eq!(
        checks_in(&ir, "swallows"),
        1,
        "the wrapper still asks: that question is what its `catch` dispatches on"
    );
    assert!(
        ir.contains("@swallows("),
        "the caller must actually call the wrapper, or the guard proves nothing"
    );
    assert_eq!(
        checks_in(&ir, "caller"),
        0,
        "everything the wrapper can raise is caught inside it, so the call into \
         it has nothing to ask about"
    );
}

#[test]
fn a_partly_caught_call_keeps_the_callers_check() {
    let ir = raw(PARTLY_CAUGHT);
    assert!(
        checks_in(&ir, "caller") > 0,
        "an exception the wrapper lets out must keep the check at the call into \
         it — without this half, a guard asserting 0 checks would also pass on a \
         compiler that never emits one"
    );
}
