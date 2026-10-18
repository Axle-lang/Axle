//! IR-text guard for the silent write channel of conditional-fault elision
//! (`hir_analyses::relational::fault_lower::write`).
//!
//! `ArrayList.set` answers a bad index with `false` and writes nothing — it does
//! not throw — so its fault is invisible to a caller that discards the result.
//! A discarded `h.set(i, v)` that the relational proof puts in range becomes the
//! raw store; the pair:
//!
//!   * `arraylist_set_guarded_write_covered.axle` — each `set` sits under
//!     `i < h.size()` with a counter that starts at zero.
//!   * `arraylist_set_guarded_write_uncovered.axle` — the index is bounded by a
//!     count nothing relates to the list, so the checked call must stay.
//!
//! Read in the module codegen emitted rather than after LLVM: a call that the
//! pipeline later inlines still shows what sema licensed, and the control keeps
//! its call here whatever the optimiser would do with it.

use super::ir_counts::accessor_calls;
use super::support::raw_ir;

const COVERED: &str =
    "tests/samples/compile_pass/optimize/arraylist_set_guarded_write_covered.axle";
const UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/arraylist_set_guarded_write_uncovered.axle";

/// Calls to an `ArrayList` `set` accessor in the emitted module; the control's
/// non-zero count is what proves the recognition still matches.
fn set_calls(ir: &str) -> usize {
    accessor_calls(ir, "set")
}

#[test]
fn test_guarded_discarded_set_is_replaced_by_the_raw_store() {
    let covered = set_calls(&raw_ir(COVERED));
    assert_eq!(
        covered, 0,
        "a discarded `set` proven in range is the raw store, so no call to the \
         accessor is left: {covered} found"
    );
}

#[test]
fn test_unbounded_set_keeps_the_checked_call() {
    let uncovered = set_calls(&raw_ir(UNCOVERED));
    assert!(
        uncovered > 0,
        "an index nothing bounds by the list must keep the checked `set` - without \
         this half the covered assertion would also pass on a build that removes \
         every `set` call, or on a callee name this scan does not recognise"
    );
}
