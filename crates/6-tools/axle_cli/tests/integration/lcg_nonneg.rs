//! `-O3` IR guard for the loop-carried non-negativity elision.
//!
//! `hir_analyses::range` proves an LCG-derived index non-negative (`seed` stays
//! in `[0, 2147483647)`, and a non-negative dividend's remainder is
//! non-negative), records the `get(idx)` argument in `nonneg_values`, and
//! codegen emits `assume(idx >= 0)` at the call plus unsigned div/rem. After
//! LLVM inlines `ArrayList.get`, the `index < 0` guard, the `T | null` it
//! feeds, and the signed remainders all vanish.
//!
//! Both the naive (`O1`) and optimised (`O3`) builds exit `0`, so a regression
//! — the stamp not firing, or the `assume` not emitted — would be invisible to
//! the run-only corpus. This asserts on the emitted IR at both levels instead:
//! `O1` proves codegen emits the `assume` (and keeps the nullable, no inlining
//! yet); `O3` proves the guard, nullable, and `srem` are gone.

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/lcg_nonneg_read.axle";

fn count(ir: &str, needle: &str) -> usize {
    ir.matches(needle).count()
}

#[test]
fn lcg_nonneg_read_folds_guard_and_nullable_at_o3() {
    let sample = workspace_root().join(SAMPLE);
    let o1 = emit_ir(&sample, OptLevel::O1).expect("O1 emit");
    let o3 = emit_ir(&sample, OptLevel::O3).expect("O3 emit");

    // O1: no inlining yet, so codegen's own output is visible. The stamp fired
    // ⇒ `assume(idx >= 0)` calls are emitted, and the nullable `?? -1` is still
    // there (the guard folds only once `get` inlines under the assume at O2+).
    assert!(
        count(&o1, "call void @llvm.assume") > 0,
        "codegen must emit `assume(idx >= 0)` for the proven-nonneg index at O1"
    );
    assert!(
        count(&o1, "coalesce.select") > 0,
        "the `?? -1` nullable is expected to survive at O1 (no inlining)"
    );

    // O3: the assume dominates the inlined `get`, so the `index < 0` guard and
    // the tagged-nullable select fold away, and every remainder goes unsigned.
    assert_eq!(
        count(&o3, "coalesce.select"),
        0,
        "the `?? -1` nullable select must fold away at O3:\n{o3}"
    );
    assert_eq!(
        count(&o3, "srem "),
        0,
        "signed remainders must become `urem` once the index is proven >= 0:\n{o3}"
    );
    assert!(
        count(&o3, "urem ") > 0,
        "expected unsigned remainders after the non-negativity proof:\n{o3}"
    );
}
