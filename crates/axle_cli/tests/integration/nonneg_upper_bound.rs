//! IR-text guard for the full-interval generalisation of `nonneg_values`.
//!
//! `hir_analyses::range` now records the full proven interval of a
//! non-negative call argument, not just its sign: a `for`-of induction
//! variable seeded to `[0, N)` carries a genuinely finite upper bound.
//! Codegen's `expr::args::assume_nonneg_if_stamped` reads it and emits a
//! second `assume(arg <= hi)` alongside the existing `assume(arg >= lo)`
//! whenever `hi` is finite (not the sentinel `POS_INF`).
//!
//! `tests/samples/compile_pass/optimize/nonneg_interval_upper_bound.axle`
//! passes `for (i of 0..1024)`'s `i` (proven `[0, 1023]`) to `bounded`,
//! whose guard `idx < 0 || idx >= 1024` can only ever fire on the *lower*
//! half from the sign fact alone. The finite upper bound is what proves the
//! `idx >= 1024` half dead too — so the guard's `-1` sentinel return folds
//! away entirely. This is the discriminating signal: with only the sign
//! (the pre-generalisation behaviour) the `idx >= 1024` branch, and its
//! `ret i32 -1`, would survive.

use super::support::{emit_ir, workspace_root};
use axle_codegen::OptLevel;

const SAMPLE: &str = "tests/samples/compile_pass/optimize/nonneg_interval_upper_bound.axle";

fn count(ir: &str, needle: &str) -> usize {
    ir.matches(needle).count()
}

#[test]
fn nonneg_interval_upper_bound_emitted_and_folds_dead_guard() {
    let sample = workspace_root().join(SAMPLE);
    let o0 = emit_ir(&sample, OptLevel::O0).expect("O0 emit");
    let o3 = emit_ir(&sample, OptLevel::O3).expect("O3 emit");

    // O0, no LLVM optimisation: codegen's own two assumes are both visible —
    // the sign (existing behaviour) and the new upper bound the induction
    // variable's `[0, 1023]` interval carries.
    assert!(
        count(&o0, "call void @llvm.assume") >= 2,
        "codegen must emit both the sign and upper-bound assumes at O0:\n{o0}"
    );

    // The core of the generalisation: the finite `hi` (1023) is read off the
    // interval and materialised as the upper-bound compare. Without it the
    // interval would carry `POS_INF` and no such compare would exist.
    assert_eq!(
        count(&o0, "idx.upper_bound = icmp sle i32"),
        1,
        "exactly one upper-bound compare against the induction variable's finite hi:\n{o0}"
    );

    // The end-to-end payoff, and the signal that the *upper* bound (not just
    // the sign) drove it: the guard's `idx >= 1024` half is proven dead, so
    // the whole `-1` sentinel return is unreachable and its literal `ret i32
    // -1` is gone. Holds already at O0 (sema folds against the proven
    // interval) and remains true once LLVM has run its full pipeline at O3.
    assert_eq!(
        count(&o0, "ret i32 -1"),
        0,
        "the finite upper bound proves the `-1` guard dead — folded at O0:\n{o0}"
    );
    assert_eq!(
        count(&o3, "ret i32 -1"),
        0,
        "the `-1` sentinel return stays unreachable through the O3 pipeline:\n{o3}"
    );
}
