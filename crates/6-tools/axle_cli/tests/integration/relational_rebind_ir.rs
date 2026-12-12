//! IR-text guard for the shared self-field write scan
//! (`axle_sema_passes::hir_analyses::bounds::relational::container::field_write`).
//!
//! The grow-helper recognition, the positivity fixpoint and the
//! grow-precondition taint all ask "which fields does this body rewrite?", and
//! the answer must count every store form the language has — `self.F = v`,
//! `self.F op= v`, `self.F++` — through `self`, a self-alias or a bare binding.
//! The two samples are identical but for one `-=`:
//!
//!   * `relational_rebind_compound_covered.axle` — `__regrow` rebinds `cap`
//!     exactly once (`self.cap = newCap`), so the capacity floor `cap >= 1`
//!     holds and the masked `self.buf[slot]` in the unbounded probe elides.
//!   * `relational_rebind_compound_uncovered.axle` — the same helper adds
//!     `self.cap -= 1`, a second write to `cap`, so the floor is not established
//!     and the identical access keeps its check.
//!
//! Compared at O1 on the *relative* trap count. A recognition that read only
//! `Assign` would miss the `-=`, keep the floor, and make the two counts equal —
//! the fail-without-fix property.

use axle_common::abi::symbol;

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const COVERED: &str = "tests/samples/compile_pass/optimize/relational_rebind_compound_covered.axle";
const UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_rebind_compound_uncovered.axle";

/// The out-of-bounds traps left in a sample's raw module — one per surviving
/// bounds check on the masked access.
fn oob_traps(sample: &str) -> usize {
    let path = workspace_root().join(sample);
    let ir = emit_ir_raw(&path, OptLevel::O1).unwrap_or_else(|e| panic!("O1 emit {sample}: {e}"));
    ir.matches(&format!("@{}", symbol::PANIC_OOB)).count()
}

/// A compound rebind of the capacity field is a write the recognition must
/// count: seeing it drops the `cap >= 1` floor and keeps the masked check the
/// assign-only helper elides. Reading only `self.cap = …` makes the two counts
/// collapse to equality.
#[test]
fn test_compound_rebind_of_the_capacity_field_drops_the_floor() {
    let covered = oob_traps(COVERED);
    let uncovered = oob_traps(UNCOVERED);

    assert!(
        uncovered > 0,
        "the compound-rebind control must keep at least one masked check, or \
         this test measures nothing"
    );
    assert!(
        covered < uncovered,
        "a `self.cap -= 1` beside `self.cap = newCap` means the helper no longer \
         certifies `cap' == newCap`, so the capacity floor drops and the masked \
         access keeps the check the assign-only helper elides:\n\
         covered traps = {covered}, uncovered traps = {uncovered}"
    );
}
