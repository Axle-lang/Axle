//! IR-text guard for the remainder `range` reads out of `x - (x / c) * c`
//! (`hir_analyses::bounds::range::remainder`) and for the branch refinement that
//! carries a corrected remainder to `[0, c - 1]`.
//!
//! The pair:
//!
//!   * `remainder_corrected_index_needs_no_trap.axle` — a ring slot
//!     `mz * 17 + mx` where each coordinate is `v - (v / 17) * 17`, plus 17 when
//!     negative: `[0, 288]` over a 289-cell table.
//!   * `remainder_uncorrected_index_keeps_trap.axle` — the same slot without the
//!     correction, which can be negative.
//!
//! Read at O1 by the bounds trap's call: it is either emitted or proven away. The
//! control keeps its trap, which stops the first assertion from passing on a
//! build that removes every bounds check.

use axle_codegen::OptLevel;

use super::support::bounds_traps_at;

const CORRECTED: &str =
    "tests/samples/compile_pass/optimize/remainder_corrected_index_needs_no_trap.axle";
const UNCORRECTED: &str =
    "tests/samples/compile_pass/optimize/remainder_uncorrected_index_keeps_trap.axle";

#[test]
fn test_corrected_remainder_ring_index_needs_no_bounds_trap() {
    let traps = bounds_traps_at(CORRECTED, OptLevel::O1);
    assert_eq!(
        traps, 0,
        "each coordinate is in [0, 16], so the slot is in [0, 288] and fits the table: \
         {traps} trap(s) left"
    );
}

#[test]
fn test_uncorrected_remainder_ring_index_keeps_its_bounds_trap() {
    let traps = bounds_traps_at(UNCORRECTED, OptLevel::O1);
    assert!(
        traps > 0,
        "a remainder in (-17, 17) can make the slot negative, so the access must keep \
         its trap"
    );
}
