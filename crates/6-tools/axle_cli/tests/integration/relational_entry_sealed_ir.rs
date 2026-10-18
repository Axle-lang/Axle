//! IR-text guard for the call-site completeness an interprocedural entry fact rests on
//! (`relational::interproc::sealed_callees`).
//!
//! `headSum` reads slot zero of its container parameter; that read loses its bounds
//! guard only when every caller proves the container non-empty. The pair:
//!
//!   * `relational_entry_floor_covered.axle` — the only caller fills the container
//!     first, so the fact holds and the guard folds.
//!   * `relational_entry_unrecorded_caller_uncovered.axle` — the same caller, plus a
//!     second one the relational CFG refuses to model that passes an empty container.
//!     The recorded sites alone would still read as "every caller proves it".
//!
//! Counted in the module codegen emitted so LLVM cannot fold the null path behind
//! the pass's back, and by unproven reads in `headSum` ([`unproven_reads_in`])
//! rather than by nullable box: an unproven read is opened into a ternary and
//! builds no box. Scoped to `headSum` because `emptyProbe` holds a loop compare
//! of its own.

use super::support::unproven_reads_in;

const READER: &str = "headSum";

const COVERED: &str = "tests/samples/compile_pass/optimize/relational_entry_floor_covered.axle";
const UNRECORDED_CALLER: &str =
    "tests/samples/compile_pass/optimize/relational_entry_unrecorded_caller_uncovered.axle";

#[test]
fn test_entry_fact_withheld_when_a_caller_was_never_recorded() {
    let covered = unproven_reads_in(COVERED, READER);
    let uncovered = unproven_reads_in(UNRECORDED_CALLER, READER);
    assert!(
        uncovered > covered,
        "a caller the analysis never recorded passes an empty container, so slot zero \
         must keep its guard: covered unproven reads = {covered}, uncovered = {uncovered}"
    );
}
