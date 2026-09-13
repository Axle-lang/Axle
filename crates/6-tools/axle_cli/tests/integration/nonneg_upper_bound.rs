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
//! Read on the **raw** (pre-pipeline) module. What this asserts is what *our*
//! passes proved, and the `-O1` pipeline now runs `early-cse`, which proves some
//! of it by itself on samples this small — it elides the control's guards too,
//! and the comparison stops separating the two. The raw module is the one place
//! only sema has acted.

use axle_codegen::OptLevel;

use super::support::{emit_ir, emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/nonneg_interval_upper_bound.axle";

fn count(ir: &str, needle: &str) -> usize {
    ir.matches(needle).count()
}

#[test]
fn nonneg_interval_upper_bound_emitted_and_folds_dead_guard() {
    let sample = workspace_root().join(SAMPLE);
    let o1 = emit_ir_raw(&sample, OptLevel::O1).expect("O1 emit");
    // The pipeline's own answer at `-O1`, kept apart from the raw module above:
    // one assertion is about what codegen *emitted* (the two assumes, visible
    // only before any pass runs) and the next is about what the pipeline then
    // *folded*. Reading both off one dump forces a choice between them.
    let o0_opt = emit_ir(&sample, OptLevel::O1).expect("O1 emit");
    let o3 = emit_ir(&sample, OptLevel::O3).expect("O3 emit");

    // O1, no LLVM optimisation: codegen's own two assumes are both visible —
    // the sign (existing behaviour) and the new upper bound the induction
    // variable's `[0, 1023]` interval carries.
    assert!(
        count(&o1, "call void @llvm.assume") >= 2,
        "codegen must emit both the sign and upper-bound assumes at O1:\n{o1}"
    );

    // The core of the generalisation: the finite `hi` (1023) is read off the
    // interval and materialised as the upper-bound compare. Without it the
    // interval would carry `POS_INF` and no such compare would exist.
    assert_eq!(
        count(&o1, "idx.upper_bound = icmp sle i32"),
        1,
        "exactly one upper-bound compare against the induction variable's finite hi:\n{o1}"
    );

    // The end-to-end payoff, and the signal that the *upper* bound (not just
    // the sign) drove it: the guard's `idx >= 1024` half is proven dead, so
    // the whole `-1` sentinel return is unreachable and its literal `ret i32
    // -1` is gone. Holds already at O1 (sema folds against the proven
    // interval) and remains true once LLVM has run its full pipeline at O3.
    assert_eq!(
        count(&o0_opt, "ret i32 -1"),
        0,
        "the finite upper bound proves the `-1` guard dead — folded at O1:\n{o0_opt}"
    );
    assert_eq!(
        count(&o3, "ret i32 -1"),
        0,
        "the `-1` sentinel return stays unreachable through the O3 pipeline:\n{o3}"
    );
}
