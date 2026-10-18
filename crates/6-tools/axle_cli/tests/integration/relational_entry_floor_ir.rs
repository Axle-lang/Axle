//! IR-text guard for the strict bound an interprocedural entry fact carries
//! (`relational::interproc::whole_program::sites::granted_entry_facts`).
//!
//! `headSum` reads slot zero of its container parameter. That read can lose its
//! bounds guard only when every caller proves the container non-empty — the
//! relation `0 - ContainerSize(h) <= -1`. An entry fact kept as `<= 0` states only
//! `size >= 0`, which no read of slot zero can use. The pair:
//!
//!   * `relational_entry_floor_covered.axle` — the sole call follows an `add`.
//!   * `relational_entry_floor_uncovered.axle` — the container is never filled.
//!
//! Counted in the module codegen emitted so LLVM cannot fold the null path behind
//! the pass's back, and by unproven reads in `headSum` ([`unproven_reads_in`])
//! rather than by nullable box: an unproven read is opened into a ternary and
//! builds no box.

use super::support::unproven_reads_in;

const READER: &str = "headSum";

const COVERED: &str = "tests/samples/compile_pass/optimize/relational_entry_floor_covered.axle";
const UNCOVERED: &str = "tests/samples/compile_pass/optimize/relational_entry_floor_uncovered.axle";

#[test]
fn test_entry_fact_keeps_its_strict_bound_so_slot_zero_needs_no_null_path() {
    let covered = unproven_reads_in(COVERED, READER);
    let uncovered = unproven_reads_in(UNCOVERED, READER);
    assert!(
        covered < uncovered,
        "a caller proving `size >= 1` must fold the slot-zero guard the empty-container \
         control keeps: covered unproven reads = {covered}, uncovered = {uncovered}"
    );
}
