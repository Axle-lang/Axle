//! IR-text guard for `loop_bounds_hoist` judging a method call by the function
//! it names.
//!
//! A hoisted loop forms its precheck's upper index with `idx.span.max`; a loop
//! that keeps its per-iteration guards forms none. Read in the module codegen
//! emitted, scoped to the function holding the loop, because the linked stdlib
//! bodies hoist loops of their own.
//!
//!   * `loop_hoist_method_call.axle` — the body calls a read-only method.
//!   * `loop_hoist_method_call_writes_keeps_guard.axle` — the control: the method
//!     stores a field, so the loop keeps its guards. Without it the first
//!     assertion would also pass on a pass that hoisted past every method.

use axle_codegen::labels;

use super::support::{function_body, raw_ir};

const READ_ONLY: &str = "tests/samples/compile_pass/optimize/loop_hoist_method_call.axle";
const WRITING: &str =
    "tests/samples/compile_pass/optimize/loop_hoist_method_call_writes_keeps_guard.axle";

/// Precheck span computations in `function` of `sample`.
fn prechecks_in(sample: &str, function: &str) -> usize {
    function_body(&raw_ir(sample), function)
        .lines()
        .filter(|line| line.contains(labels::LL_IDX_SPAN_MAX))
        .count()
}

#[test]
fn test_loop_calling_a_read_only_method_hoists_its_bounds_checks() {
    let prechecks = prechecks_in(READ_ONLY, "quantizeAll");
    assert!(
        prechecks > 0,
        "a method whose stamp is write-free cannot move an array, so the loop's guards \
         must become preheader prechecks: none formed"
    );
}

#[test]
fn test_loop_calling_a_method_that_writes_a_field_keeps_its_bounds_checks() {
    let prechecks = prechecks_in(WRITING, "countAll");
    assert_eq!(
        prechecks, 0,
        "a method that stores memory carries no write-free stamp, so the loop must keep \
         its per-iteration guards: {prechecks} precheck(s) formed"
    );
}
