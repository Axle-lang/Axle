//! IR-text guard for the C-style `for` **update** node the relational
//! difference-bound engine stamps (`axle_sema_passes::hir_analyses::relational`).
//!
//! In `for (init; cond; update)` the update runs on the loop's latch, and a
//! bounds-sensitive store there (`a[i] = 0`) may elide its check when the header
//! guard `i + 1 < n` joins to a dominating `n <= a.length` to prove
//! `i < a.length`. The verdict must land on the **real** update node: written on
//! a copy of the update it reaches nothing the HIR holds, codegen emits the trap
//! anyway, and the elision is lost with no diagnostic.
//!
//! The two samples are identical but for the linking guard:
//!
//!   * `relational_forloop_update.axle` wraps the loop in `if (n <= a.length)`,
//!     so the chain closes and the update's `a[i] = 0` trap folds away.
//!   * `relational_forloop_update_uncovered.axle` drops that guard, so the header
//!     bounds `i` only against the unrelated parameter `n` and the identical
//!     store keeps its trap.
//!
//! The discriminating signal is the *relative* count of `axle_panic_oob`
//! **calls**: the covered sample must carry strictly fewer than the uncovered
//! control, and the control must carry at least one or the comparison would hold
//! vacuously. A stamp written on a copy of the update lands nowhere the HIR
//! holds, so both samples keep the trap and the counts collapse to equality — the
//! fail-without-fix property. Compared at O1 and read on the **raw**
//! (pre-pipeline) module, so this measures what our passes decided rather than
//! what LLVM's `early-cse` folded behind them.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const COVERED: &str = "tests/samples/compile_pass/optimize/relational_forloop_update.axle";
const UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_forloop_update_uncovered.axle";

/// The out-of-bounds trap **calls** left in the emitted module — one per
/// surviving bounds check on the update's store.
///
/// Anchored at the line start (not a bare substring) and requiring `call `: the
/// module also carries a `declare void @axle_panic_oob(...)` line, which a bare
/// symbol match would count, so a sample that elided the store entirely would
/// still read non-zero and stop separating from its twin.
fn oob_traps(ir: &str) -> usize {
    ir.lines()
        .filter(|line| line.trim_start().starts_with("call void @axle_panic_oob"))
        .count()
}

/// The update's elision must reach the real node: the covered sample's `a[i] = 0`
/// store folds its trap, so it carries strictly fewer `axle_panic_oob` calls than
/// the uncovered twin whose header bounds `i` only against the unrelated `n`. A
/// stamp written on a copy of the update reaches nothing the HIR holds, the HIR
/// keeps the trap, and the two counts collapse to equality.
#[test]
fn test_c_style_for_update_elides_under_the_length_bound_the_uncovered_twin_keeps() {
    let covered = emit_ir_raw(&workspace_root().join(COVERED), OptLevel::O1)
        .expect("O1 emit for-update covered");
    let uncovered = emit_ir_raw(&workspace_root().join(UNCOVERED), OptLevel::O1)
        .expect("O1 emit for-update uncovered");

    assert!(
        oob_traps(&uncovered) > 0,
        "the uncovered twin must keep the update's bounds check, or this test \
         measures nothing:\n{uncovered}"
    );
    assert!(
        oob_traps(&covered) < oob_traps(&uncovered),
        "the update's `a[i]` store must elide under the dominating `n <= a.length` \
         the uncovered twin keeps:\n\
         covered traps = {}, uncovered traps = {}\ncovered IR:\n{covered}\nuncovered IR:\n{uncovered}",
        oob_traps(&covered),
        oob_traps(&uncovered),
    );
}
