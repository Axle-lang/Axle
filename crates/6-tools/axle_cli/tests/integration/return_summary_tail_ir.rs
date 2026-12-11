//! IR-text guard for the second return carrier
//! (`axle_hir::query::return_sites` → `axle_sema_passes::hir_analyses::return_summary`).
//!
//! A function hands its value back through two unrelated HIR carriers: an
//! explicit `HirStmtKind::Return(Some(e))`, and the body's lifted tail
//! expression in `HirBlock::result`. The second is not a statement, so a
//! statement walk never reaches it, and a summary producer that walks statements
//! joins over a **proper subset** of the returns while believing it has them
//! all. That is not a weaker bound — it is a false one.
//!
//! The pair:
//!
//!   * `return_summary_tail_covered.axle` — `pick` returns *only* through its
//!     tail, confined to `[0, 3]` by the body's own moduli, so `slots[pick(i)]`
//!     on a four-element array drops its bounds check. Blind to the tail, the
//!     producer sees no return at all, publishes nothing, and the check returns.
//!   * `return_summary_tail_unproven.axle` — `pick` returns `0` on one path and
//!     its tail `s % 5` on the other. Joined over both that is `[0, 4]`, which
//!     does not fit `[0, 4)` and keeps the check. Joined over the explicit
//!     `return` alone it is `[0, 0]`, and the check is **elided on an index the
//!     analysis has no bound for**.
//!
//! So the two halves fail in opposite directions without the fix — covered
//! gains a check, unproven loses one — which is what makes the pair a gate
//! rather than a snapshot. Read at O1 on the absolute count: each sample has
//! exactly one indexed access, and the guard is either emitted or not.
//!
//! Both samples exit 0 either way. `unproven`'s elided read is in bounds *by
//! accident of the value* (`s` never exceeds 3 at runtime), which is precisely
//! why the run corpus cannot catch this and the assertion is on the IR.

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const COVERED: &str = "tests/samples/compile_pass/optimize/return_summary_tail_covered.axle";
const UNPROVEN: &str = "tests/samples/compile_pass/optimize/return_summary_tail_unproven.axle";

/// The emitted bounds compare. One per surviving check.
const BOUNDS_CMP: &str = "idx.bounds.cmp";

fn bounds_checks(sample: &str) -> usize {
    let path = workspace_root().join(sample);
    let ir = emit_ir(&path, OptLevel::O1).expect("the sample must compile");
    ir.matches(BOUNDS_CMP).count()
}

/// A tail-only return is summarised, so the caller's index is bounded and the
/// check goes. Fails the moment the tail carrier stops being enumerated: the
/// producer then finds no return in this body at all.
#[test]
fn return_summary_reads_a_tail_only_return() {
    let n = bounds_checks(COVERED);
    assert_eq!(
        n, 0,
        "a body returning only through its tail expression must still be \
         summarised — its result is confined to [0, 3] and the four-element \
         access is provably in bounds, got {n} bounds compare(s)"
    );
}

/// …and a body returning through **both** carriers is summarised from both, so
/// it proves too little here and keeps its check. This is the half that fails
/// unsoundly: joined over the explicit `return` alone the summary claims the
/// result is always `0`, and the check is dropped on an index nothing bounds.
#[test]
fn return_summary_joins_the_tail_with_the_explicit_return() {
    let n = bounds_checks(UNPROVEN);
    assert!(
        n >= 1,
        "a body that also returns its tail `s % 5` must be summarised from both \
         carriers — over the explicit `return 0;` alone the summary reads \
         [0, 0] and the bounds check is elided on an unbounded index, got \
         {n} bounds compare(s)"
    );
}
