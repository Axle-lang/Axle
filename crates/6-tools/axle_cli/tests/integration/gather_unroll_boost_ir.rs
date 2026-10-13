//! The raised unroll factor reaches only the loops it pays on.
//!
//! `hir_analyses::loop_unroll` stamps `Boost(RANDOM_ACCESS_UNROLL_FACTOR)` on a
//! gather loop, and codegen turns the stamp into `llvm.loop.unroll.count` on the
//! back-edge. The metadata in the module Axle emits is the whole observable
//! difference between a loop that was copied eight times and one that was not.
//!
//! The two halves differ only by the size of the loop body, so the small loop
//! is what makes the large one mean something: a pass that never boosted would
//! pass the second assertion and fail the first.

use axle_codegen::OptLevel;

use super::support::raw_ir_at;

const SMALL: &str = "tests/samples/compile_pass/optimize/gather_small_loop_keeps_unroll_boost.axle";
const LARGE: &str =
    "tests/samples/compile_pass/optimize/gather_large_body_loop_skips_unroll_boost.axle";

/// The metadata key codegen writes for a stamped unroll factor.
const UNROLL_COUNT: &str = "llvm.loop.unroll.count";

/// A short histogram loop keeps the raised factor.
#[test]
fn gather_unroll_boost_is_kept_on_a_small_gather_loop() {
    let ir = raw_ir_at(SMALL, OptLevel::O1);

    assert!(
        ir.contains(UNROLL_COUNT),
        "a small scattered-read loop must carry {UNROLL_COUNT}:\n{ir}"
    );
}

/// The same scattered reads in a large body get no raised factor.
#[test]
fn gather_unroll_boost_is_withheld_from_a_large_body_loop() {
    let ir = raw_ir_at(LARGE, OptLevel::O1);

    assert!(
        !ir.contains(UNROLL_COUNT),
        "a large-body loop must not carry {UNROLL_COUNT}:\n{ir}"
    );
}
