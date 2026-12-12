//! IR-text guard for `loop_bounds_hoist` judging a method call by what the
//! function it names does.
//!
//! A hoisted loop forms its precheck's upper index with `idx.span.max`; a loop
//! that keeps its per-iteration guards forms none. Read in the module codegen
//! emitted, scoped to the function holding the loop, because the linked stdlib
//! bodies hoist loops of their own.
//!
//!   * `loop_hoist_method_call.axle` — the body calls a read-only method.
//!   * `loop_hoist_callee_stores.axle` — the method branches and stores scalar
//!     fields and an array element: no purity stamp holds it, yet it cannot
//!     move an array, so the loop still hoists.
//!   * `loop_hoist_method_call_writes_keeps_guard.axle` — the control: the
//!     method re-points the array the loop indexes, so the loop keeps its
//!     guards. Without it the two assertions above would also pass on a pass
//!     that hoisted past every method.
//!   * `loop_hoist_trait_method_call.axle` — the call goes through a trait and
//!     every implementer is read-only: the loop hoists.
//!   * `loop_hoist_trait_method_call_writes_keeps_guard.axle` — one implementer
//!     re-points the array the loop indexes, so the loop keeps its guards.

use axle_codegen_lowering::labels;

use super::support::{function_body, raw_ir};

const READ_ONLY: &str = "tests/samples/compile_pass/optimize/loop_hoist_method_call.axle";
const TRAIT_READ_ONLY: &str =
    "tests/samples/compile_pass/optimize/loop_hoist_trait_method_call.axle";
const TRAIT_REPOINTS: &str =
    "tests/samples/compile_pass/optimize/loop_hoist_trait_method_call_writes_keeps_guard.axle";
const STORES: &str = "tests/samples/compile_pass/optimize/loop_hoist_callee_stores.axle";
const REPOINTS: &str =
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
fn test_loop_calling_a_method_that_stores_scalars_hoists_its_bounds_checks() {
    let prechecks = prechecks_in(STORES, "noteAll");
    assert!(
        prechecks > 0,
        "a method that stores only scalars and always returns cannot move an array, so the \
         loop's guards must become preheader prechecks: none formed"
    );
}

#[test]
fn test_loop_calling_through_a_trait_of_read_only_implementers_hoists_its_bounds_checks() {
    let prechecks = prechecks_in(TRAIT_READ_ONLY, "scaleAll");
    assert!(
        prechecks > 0,
        "every body the trait slot can run is stable, so the loop's guards must become \
         preheader prechecks: none formed"
    );
}

#[test]
fn test_loop_calling_through_a_trait_with_a_repointing_implementer_keeps_its_bounds_checks() {
    let prechecks = prechecks_in(TRAIT_REPOINTS, "walk");
    assert_eq!(
        prechecks, 0,
        "one implementer of the slot replaces the array the loop indexes, so the loop must \
         keep its per-iteration guards: {prechecks} precheck(s) formed"
    );
}

#[test]
fn test_loop_calling_a_method_that_repoints_an_array_keeps_its_bounds_checks() {
    let prechecks = prechecks_in(REPOINTS, "walk");
    assert_eq!(
        prechecks, 0,
        "a method that replaces the array the loop indexes must leave the loop its \
         per-iteration guards: {prechecks} precheck(s) formed"
    );
}
