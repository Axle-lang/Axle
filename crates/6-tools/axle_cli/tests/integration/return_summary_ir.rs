//! IR-text guard for the return summary a call result is read through
//! (`hir_analyses::shared::return_summary`, read by `range`'s `Call` arm).
//!
//! Two pairs, each a refusal beside an acceptance over a near-identical program:
//!
//!   * a class method that folds any integer into `[0, 16]`, reached through a
//!     binding — `remainder_method_index_needs_no_trap.axle` — against the same
//!     fold corrected with a field of the receiver, which the analysis reads as
//!     unbounded (`remainder_method_unbounded_index_keeps_trap.axle`);
//!   * a function that only reads its parameter
//!     (`param_read_only_return_needs_no_trap.axle`) against one that copies it
//!     into a `var` and steps the copy before returning it
//!     (`param_copy_rewritten_return_keeps_trap.axle`), whose result the entry
//!     interval of the parameter does not bound.
//!
//! Read at O1 by the bounds trap's call: it is either emitted or proven away. Each
//! control keeps its trap, which stops its acceptance from passing on a build that
//! removes every bounds check.

use axle_codegen::OptLevel;

use super::support::bounds_traps_at;

const METHOD_FOLDED: &str =
    "tests/samples/compile_pass/optimize/remainder_method_index_needs_no_trap.axle";
const METHOD_FIELD_CORRECTED: &str =
    "tests/samples/compile_pass/optimize/remainder_method_unbounded_index_keeps_trap.axle";
const PARAM_READ_ONLY: &str =
    "tests/samples/compile_pass/optimize/param_read_only_return_needs_no_trap.axle";
const PARAM_REWRITTEN: &str =
    "tests/samples/compile_pass/optimize/param_copy_rewritten_return_keeps_trap.axle";

#[test]
fn test_method_result_in_a_proven_range_needs_no_bounds_trap() {
    let traps = bounds_traps_at(METHOD_FOLDED, OptLevel::O1);
    assert_eq!(
        traps, 0,
        "wrap(a) * 17 + wrap(b) is in [0, 288] and fits the 289-cell table: {traps} trap(s) left"
    );
}

#[test]
fn test_method_result_corrected_by_a_field_keeps_its_bounds_trap() {
    let traps = bounds_traps_at(METHOD_FIELD_CORRECTED, OptLevel::O1);
    assert!(
        traps > 0,
        "a field reads as unbounded, so the method's result is too and the access must keep \
         its trap"
    );
}

#[test]
fn test_read_only_parameter_result_needs_no_bounds_trap() {
    let traps = bounds_traps_at(PARAM_READ_ONLY, OptLevel::O1);
    assert_eq!(
        traps, 0,
        "`v % 8` for `v` proven in [4, 7] is in [0, 7] and fits the 8-cell table: {traps} \
         trap(s) left"
    );
}

#[test]
fn test_rewritten_parameter_copy_result_keeps_its_bounds_trap() {
    let traps = bounds_traps_at(PARAM_REWRITTEN, OptLevel::O1);
    assert!(
        traps > 0,
        "the body returns its copy stepped to `v + 1`, up to 8 for the `v` the caller proved, \
         so the access must keep its trap"
    );
}
