//! IR-text guard: a call into a function whose exceptions are all caught where
//! it is written emits no `axle_has_exception` poll in **its** caller.
//!
//! `may_throw` propagates along the sites that let an exception out, not along
//! the plain call edges: a `try` that handles the whole `!` set of the call it
//! wraps leaves nothing for the enclosing function to answer for, so that
//! function is clean and its own callers pay no poll.
//!
//! Both halves are asserted on one program. Inside the wrapper the poll must
//! **stay** — it is the mechanism the `catch` dispatches on — while at the call
//! *into* the wrapper it must be gone. A guard asserting only the second would
//! pass on a compiler that emitted no poll anywhere.
//!
//! Read on the **raw** module: the poll is codegen's, and the `-O1` pipeline
//! would erase or duplicate it before the count meant anything.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const FULLY_CAUGHT: &str = "tests/samples/compile_pass/exceptions/caught_call_marks_no_caller.axle";
const PARTLY_CAUGHT: &str =
    "tests/samples/compile_pass/exceptions/caught_call_of_one_error_marks_the_caller.axle";

/// The `axle_has_exception` polls inside one function of the raw module.
fn polls_in(ir: &str, function: &str) -> usize {
    let mut inside = false;
    let mut polls = 0;
    for line in ir.lines() {
        if line.starts_with("define ") {
            inside = line.contains(&format!("@{function}("));
        } else if inside && line.contains("call i1 @axle_has_exception") {
            polls += 1;
        }
    }
    polls
}

fn raw(sample: &str) -> String {
    emit_ir_raw(&workspace_root().join(sample), OptLevel::O1)
        .unwrap_or_else(|e| panic!("raw emit {sample}: {e}"))
}

#[test]
fn a_fully_caught_call_leaves_the_caller_poll_free() {
    let ir = raw(FULLY_CAUGHT);
    assert_eq!(
        polls_in(&ir, "swallows"),
        1,
        "the wrapper still polls: that poll is what its `catch` dispatches on"
    );
    assert!(
        ir.contains("@swallows("),
        "the caller must actually call the wrapper, or the guard proves nothing"
    );
    assert_eq!(
        polls_in(&ir, "caller"),
        0,
        "everything the wrapper can raise is caught inside it, so the call into \
         it has nothing to poll for"
    );
}

#[test]
fn a_partly_caught_call_keeps_the_callers_poll() {
    let ir = raw(PARTLY_CAUGHT);
    assert!(
        polls_in(&ir, "caller") > 0,
        "an exception the wrapper lets out must keep the poll at the call into \
         it — without this half, a guard asserting 0 polls would also pass on a \
         compiler that never emits one"
    );
}
