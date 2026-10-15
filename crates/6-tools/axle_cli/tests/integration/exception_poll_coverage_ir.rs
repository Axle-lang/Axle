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
use axle_common::abi::symbol;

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

/// The runtime symbols that read or write the per-thread exception slot.
const SLOT_SYMBOLS: [&str; 3] = [
    symbol::CURRENT_EXCEPTION_CLASS_ID,
    symbol::TAKE_EXCEPTION,
    symbol::THROW,
];

/// Calls in one function of the raw module that touch the runtime's per-thread
/// exception slot.
fn runtime_slot_calls_in(ir: &str, function: &str) -> usize {
    let mut inside = false;
    let mut calls = 0;
    for line in ir.lines() {
        if line.starts_with("define ") {
            inside = line.contains(&format!("@{function}("));
        } else if inside
            && line.contains("call ")
            && SLOT_SYMBOLS.iter().any(|slot| line.contains(slot))
        {
            calls += 1;
        }
    }
    calls
}

/// Lines of one function that read the failure out of the record.
fn record_reads_in(ir: &str, function: &str) -> usize {
    let mut inside = false;
    let mut reads = 0;
    for line in ir.lines() {
        if line.starts_with("define ") {
            inside = line.contains(&format!("@{function}("));
        } else if inside && line.contains("load") && line.contains("%fail.") {
            reads += 1;
        }
    }
    reads
}

#[test]
fn a_try_around_a_tagged_callee_never_touches_the_runtime_slot() {
    let ir = raw(FULLY_CAUGHT);
    assert!(
        record_reads_in(&ir, "swallows") > 0,
        "the wrapper must read the failure from the record, or the guard below proves nothing"
    );
    assert_eq!(
        runtime_slot_calls_in(&ir, "swallows"),
        0,
        "the callee reports through its tag and its record: no class-id probe, no take,          and no re-arming, since every class that can arrive is caught here"
    );
}

#[test]
fn a_try_that_covers_the_whole_callee_set_has_no_rethrow_tail() {
    let ir = raw(FULLY_CAUGHT);
    assert!(
        !ir.contains("try.rethrow"),
        "a clause covering everything the callee can raise leaves no class to fall through on"
    );
}

#[test]
fn a_try_that_covers_part_of_the_callee_set_keeps_its_rethrow_tail() {
    let ir = raw(PARTLY_CAUGHT);
    assert!(
        ir.contains("try.rethrow"),
        "an uncovered class must still reach the tail — without this half the guard above          also passes on a compiler that never emits one"
    );
}
