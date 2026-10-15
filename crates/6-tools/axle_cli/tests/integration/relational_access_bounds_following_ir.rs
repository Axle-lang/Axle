//! IR-text guard for the bound a bounds-checked access establishes for what
//! follows it (`hir_analyses::relational::graph::cfg::access_fact`).
//!
//! `seen[nseen] = t` either traps or leaves `0 <= nseen < seen.length`. Carried
//! across the counter's step and the loop head, that places a later
//! `while (i < nseen) { seen[i] }` in range, so the read needs no guard of its
//! own. The pair:
//!
//!   * `relational_access_bounds_following_covered.axle` — the counter is stepped
//!     right after a checked store through it.
//!   * `relational_access_bounds_following_uncovered.axle` — the counter is
//!     stepped with no checked access through it, and the store goes through
//!     another counter.
//!
//! Read at O1 by the bounds trap's call. The covered store keeps its trap (nothing
//! bounds the counter before the access), so the covered sample holds exactly the
//! store's trap and the control holds that one plus the read's. Both samples also
//! run (`EXPECTED_EXIT`), so a guard removed in error shows as a missing abort in
//! the control and not only as a missing call.

use axle_codegen::OptLevel;

use super::support::bounds_traps_at;

const COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_access_bounds_following_covered.axle";
const UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_access_bounds_following_uncovered.axle";

#[test]
fn test_checked_store_through_a_counter_places_the_later_read_loop_in_range() {
    let covered = bounds_traps_at(COVERED, OptLevel::O1);
    let uncovered = bounds_traps_at(UNCOVERED, OptLevel::O1);
    assert!(
        covered < uncovered,
        "the store through `nseen` shows `nseen < seen.length`, the step keeps \
         `nseen <= seen.length`, and `i < nseen` places `seen[i]` in range: the read's \
         trap must be gone ({covered} left against {uncovered} in the control)"
    );
}

#[test]
fn test_store_through_a_counter_with_nothing_bounding_it_keeps_its_trap() {
    let covered = bounds_traps_at(COVERED, OptLevel::O1);
    assert!(
        covered > 0,
        "nothing bounds `nseen` before the store, so its own trap must stay - the \
         established bound reaches what follows the access, never the access itself"
    );
}

#[test]
fn test_counter_stepped_without_a_checked_access_keeps_the_read_trap() {
    let uncovered = bounds_traps_at(UNCOVERED, OptLevel::O1);
    assert!(
        uncovered >= 2,
        "`nseen` is never shown to be inside `seen`, so the read keeps its trap beside \
         the store's - without this half the covered assertion would also pass on a \
         build that removes every bounds check: {uncovered} left"
    );
}
