//! IR-text guard for the length a static-array field has by its type
//! (`hir_analyses::relational::invariant::static_lengths`).
//!
//! `items : i32[8]` is eight slots in every method, but no constructor or method
//! rebinds it, so the class-invariant engine never derived it, and a counter
//! guarded against the same number could not be related to the buffer. With the
//! length stated, `count <= items.length` is kept and the accesses its guard
//! places in range lose their traps. The pair:
//!
//!   * `relational_static_field_length_covered.axle` — `push` refuses at 8 over
//!     an 8-slot buffer.
//!   * `relational_static_field_length_uncovered.axle` — `push` refuses at 100,
//!     so the relation does not hold.
//!
//! Read at O1 by the bounds trap's call: it is either emitted or not. Without the
//! stated length the covered sample keeps its traps; the control keeps them either
//! way, which stops the assertion from passing on a build that removes every
//! bounds check.

use axle_codegen::OptLevel;

use super::support::bounds_traps_at;

const COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_static_field_length_covered.axle";
const UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_static_field_length_uncovered.axle";

#[test]
fn test_static_field_length_places_the_counter_guarded_accesses_in_range() {
    let covered = bounds_traps_at(COVERED, OptLevel::O1);
    assert_eq!(
        covered, 0,
        "`count <= items.length` over an 8-slot static field places `items[i]` for \
         `i < count` and `items[count]` under `count < 8` in range, so no bounds \
         trap may remain: {covered} left"
    );
}

#[test]
fn test_counter_guard_beyond_the_static_field_length_keeps_the_traps() {
    let uncovered = bounds_traps_at(UNCOVERED, OptLevel::O1);
    assert!(
        uncovered > 0,
        "a counter refused at 100 over an 8-slot buffer is not bounded by its length, \
         so a trap must stay - without this half the covered assertion would also \
         pass on a build that removes every bounds check"
    );
}
