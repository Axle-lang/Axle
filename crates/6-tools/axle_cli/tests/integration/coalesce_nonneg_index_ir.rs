//! IR-text guard for the non-negative index of `hir_analyses::accessor_coalesce`.
//!
//! A `list.get(i) ?? d` opened into the accessor's own guard keeps the `index < 0`
//! compare unless the range pass proved the actual `>= 0` — a proof filed under
//! the original argument's node id, which the opened clone does not carry.
//!
//!   * `coalesce_bounded_accessor_nonneg_index.axle` — an ascending counter: the
//!     emitted module holds no compare of the index against zero.
//!   * `coalesce_bounded_accessor_negative_index.axle` — `i - 3`, negative at
//!     first: the compare stays, and without this half the covered assertion
//!     would also pass on a build that never opens the read.
//!
//! Counted in the module codegen emitted, before LLVM can fold anything away.

use super::ir_counts::{accessor_calls, compares_below_zero};
use super::support::{function_body, raw_ir};

const NONNEG: &str =
    "tests/samples/compile_pass/optimize/coalesce_bounded_accessor_nonneg_index.axle";
const NEGATIVE: &str =
    "tests/samples/compile_pass/optimize/coalesce_bounded_accessor_negative_index.axle";

#[test]
fn test_proven_nonneg_index_drops_the_lower_half_of_the_guard() {
    let ir = raw_ir(NONNEG);
    assert_eq!(
        accessor_calls(&ir, "get"),
        0,
        "the read must be opened into its guard:\n{ir}"
    );
    let compares = compares_below_zero(function_body(&ir, "scanAscending"));
    assert_eq!(
        compares, 0,
        "an index proven >= 0 must not be compared against zero: {compares} found\n{ir}"
    );
}

#[test]
fn test_possibly_negative_index_keeps_the_lower_half_of_the_guard() {
    let ir = raw_ir(NEGATIVE);
    assert_eq!(
        accessor_calls(&ir, "get"),
        0,
        "the read must be opened into its guard:\n{ir}"
    );
    let compares = compares_below_zero(function_body(&ir, "scanShifted"));
    assert!(
        compares > 0,
        "an index that can be negative keeps its `< 0` compare:\n{ir}"
    );
}
