//! IR-text guard for the element interval of a sealed array table
//! (`hir_analyses::bounds::range::sealed_tables`).
//!
//! A local table whose every writer is a `table[i] = v` in the function that
//! declares it holds, in every cell, one of the values those writers store. The
//! three samples hold one shape each:
//!
//!   * `array_element_range_covered.axle` - the only writer stores
//!     `(state >> 30) & 3`, so reading the table as an index into a 4-bin and a
//!     16-bin array needs no bounds trap.
//!   * `array_element_range_uncovered_escapes.axle` - the table is handed to a
//!     callee that may write anything.
//!   * `array_element_range_uncovered_wide_store.axle` - one writer stores a value
//!     past the bins.
//!
//! Read at O1 by the bounds trap's call: it is either emitted or proven away. The
//! controls keep theirs, which stops the covered assertion from passing on a build
//! that removes every bounds check; each control also exits through the trap, so
//! the runtime corpus (`// EXPECTED_EXIT: 1`) sees a wrong elision as a write past
//! the array.

use axle_codegen::OptLevel;

use super::support::bounds_traps_at;

const COVERED: &str = "tests/samples/compile_pass/optimize/array_element_range_covered.axle";
const ESCAPES: &str =
    "tests/samples/compile_pass/optimize/array_element_range_uncovered_escapes.axle";
const WIDE_STORE: &str =
    "tests/samples/compile_pass/optimize/array_element_range_uncovered_wide_store.axle";

#[test]
fn test_sealed_masked_table_needs_no_bounds_trap() {
    let covered = bounds_traps_at(COVERED, OptLevel::O1);
    assert_eq!(
        covered, 0,
        "every cell is in [0, 3], so the 1-mer and 2-mer indices fit their bins: \
         {covered} trap(s) left"
    );
}

#[test]
fn test_table_handed_to_a_callee_keeps_the_trap() {
    let covered = bounds_traps_at(COVERED, OptLevel::O1);
    let escapes = bounds_traps_at(ESCAPES, OptLevel::O1);
    assert!(
        escapes > covered,
        "a callee may write any value into the table, so indexing the bins with its \
         cells must keep its trap (covered {covered}, escaping {escapes})"
    );
}

#[test]
fn test_table_with_one_wide_store_keeps_the_trap() {
    let covered = bounds_traps_at(COVERED, OptLevel::O1);
    let wide = bounds_traps_at(WIDE_STORE, OptLevel::O1);
    assert!(
        wide > covered,
        "one writer storing 100 widens every cell past the four bins, so the index \
         must keep its trap (covered {covered}, wide {wide})"
    );
}
