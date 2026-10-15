//! IR-text guard for an edge that survives a method the solver cannot model
//! (`hir_analyses::relational::invariant::literal_writes`).
//!
//! A method in a loop shape the control-flow builder refuses withdraws every
//! relation naming a field it rebinds, unless all it stores into the counter is a
//! literal the relation admits (`self.n = 0`): then the relation holds on exit
//! whatever the body does, and the class keeps `n <= items.length`. The pair:
//!
//!   * `relational_literal_reset_covered.axle` — the unmodellable method resets
//!     the counter to a literal.
//!   * `relational_literal_reset_uncovered.axle` — it stores a parameter instead.
//!
//! Read at O1 by the bounds trap's call: it is either emitted or not. The control
//! keeps its traps, which stops the assertion from passing on a build that removes
//! every bounds check.

use axle_codegen::OptLevel;

use super::support::bounds_traps_at;

const COVERED: &str = "tests/samples/compile_pass/optimize/relational_literal_reset_covered.axle";
const UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_literal_reset_uncovered.axle";

#[test]
fn test_literal_reset_in_unmodellable_method_keeps_the_class_invariant() {
    let covered = bounds_traps_at(COVERED, OptLevel::O1);
    assert_eq!(
        covered, 0,
        "a counter only ever reset to a literal stays within the buffer, so the reads \
         under `i < self.n` need no bounds trap: {covered} left"
    );
}

#[test]
fn test_non_literal_store_in_unmodellable_method_keeps_the_trap() {
    let uncovered = bounds_traps_at(UNCOVERED, OptLevel::O1);
    assert!(
        uncovered > 0,
        "storing a parameter into the counter can leave it past the buffer, so the read \
         must keep its trap - without this half the covered assertion would also pass \
         on a build that removes every bounds check"
    );
}
