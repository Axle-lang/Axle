//! IR-text guard for the relational bounds solve at a **join**
//! (`axle_sema_passes::hir_analyses::bounds::relational::dataflow::merge`).
//!
//! The sift-down pick `smallest = l`, overridden by `smallest = r` in a branch,
//! leaves the read `h.get(smallest) ?? 0` in the statement that merges the two
//! paths. Each path proves `smallest < n <= h.size()` and `0 <= smallest` through
//! a different intermediate name, so only the pinned merge keeps the relations.
//! The samples are identical but for the value the branch assigns:
//!
//!   * `relational_join_covered.axle` — `smallest = r`: both bounds hold on both
//!     paths, so the read's nullable guard is discharged.
//!   * `relational_join_upper_uncovered.axle` — `smallest = r + 2`, which can
//!     reach `h.size()`, so the read keeps its guard.
//!   * `relational_join_lower_uncovered.axle` — `smallest = r - 3`, which can be
//!     negative, so the read keeps its guard.
//!
//! Compared on the *relative* count of unproven bounded reads in `descend`, as
//! codegen emitted it. A read at the merge that drops the pinned relations leaves
//! the covered sample with the control's count — the fail-without-fix property.

use super::support::unproven_reads_in;

const COVERED: &str = "tests/samples/compile_pass/optimize/relational_join_covered.axle";
const UPPER_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_join_upper_uncovered.axle";
const LOWER_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_join_lower_uncovered.axle";

/// The function whose bounded reads the three samples compare.
const READER: &str = "descend";

/// Both bounds held on both arms discharge the read at the join; a branch value
/// the upper bound does not cover keeps it.
#[test]
fn test_join_keeps_the_upper_bound_both_arms_prove() {
    let covered = unproven_reads_in(COVERED, READER);
    let uncovered = unproven_reads_in(UPPER_UNCOVERED, READER);

    assert!(
        uncovered > 0,
        "the `r + 2` control must keep a guard, or this test measures nothing"
    );
    assert!(
        covered < uncovered,
        "`smallest < h.size()` holds on both arms of the join, so the read after \
         it is discharged; the control's `r + 2` does not, and keeps it:\n\
         covered unproven = {covered}, uncovered unproven = {uncovered}"
    );
}

/// The floor `0 <= smallest` is the other half of the obligation: an arm that can
/// go negative keeps the guard the covered sample drops.
#[test]
fn test_join_keeps_the_lower_bound_both_arms_prove() {
    let covered = unproven_reads_in(COVERED, READER);
    let uncovered = unproven_reads_in(LOWER_UNCOVERED, READER);

    assert!(
        uncovered > 0,
        "the `r - 3` control must keep a guard, or this test measures nothing"
    );
    assert!(
        covered < uncovered,
        "`0 <= smallest` holds on both arms of the join, so the read after it is \
         discharged; the control's `r - 3` does not, and keeps it:\n\
         covered unproven = {covered}, uncovered unproven = {uncovered}"
    );
}
