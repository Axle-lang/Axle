//! IR-text guard for the unsatisfiable-state rule of the relational dataflow: a
//! guard that contradicts the state it is assumed on makes the node unreachable,
//! so the contradiction's transient bounds never reach a merge.
//!
//! The pair:
//!
//!   * `relational_unsat_state_is_bottom_covered.axle` - a constant-trip producer
//!     loop stores through its counter, then a read loop runs up to that counter.
//!   * `relational_unsat_state_is_bottom_uncovered.axle` - the same shape with the
//!     counter stepped without a checked store through it.
//!
//! Read at O1 by the bounds trap's call. The covered sample holds the store's trap
//! alone; the control holds that one plus the read's, and also runs to an abort.

use axle_codegen::OptLevel;

use super::support::bounds_traps_at;

const COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_unsat_state_is_bottom_covered.axle";
const UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_unsat_state_is_bottom_uncovered.axle";

#[test]
fn test_constant_trip_producer_keeps_the_counter_bound_for_the_read_loop() {
    let covered = bounds_traps_at(COVERED, OptLevel::O1);
    let uncovered = bounds_traps_at(UNCOVERED, OptLevel::O1);
    assert!(
        covered < uncovered,
        "the loop exit under a constant trip count is a contradiction, not a source \
         of bounds: `nseen <= seen.length` must reach the read loop and drop its trap \
         ({covered} left against {uncovered} in the control)"
    );
}

#[test]
fn test_constant_trip_producer_keeps_its_own_store_trap() {
    let covered = bounds_traps_at(COVERED, OptLevel::O1);
    assert!(
        covered > 0,
        "nothing bounds the counter before the store, so its trap must stay"
    );
}

#[test]
fn test_counter_without_a_checked_store_keeps_the_read_trap_under_a_constant_trip() {
    let uncovered = bounds_traps_at(UNCOVERED, OptLevel::O1);
    assert!(
        uncovered >= 2,
        "`nseen` is never shown to be inside `seen`, so the read keeps its trap beside \
         the store's: {uncovered} left"
    );
}
