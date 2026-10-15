//! `-O3` IR guard for the loop-carried non-negativity elision.
//!
//! `hir_analyses::range` proves an LCG-derived index non-negative (`seed` stays
//! in `[0, 2147483647)`, and a non-negative dividend's remainder is
//! non-negative) and stamps the remainders that compute it, so codegen emits
//! `urem` where the operands cannot be negative. The `l.get(idx) ?? -1` read is
//! opened into the accessor's own guard (`hir_analyses::accessor_coalesce`), so
//! no call to `get` exists for an `assume(idx >= 0)` to sit at: the proof shows in
//! the unsigned remainders it produced.
//!
//! Both the naive (`O1`) and optimised (`O3`) builds exit `0`, so a regression —
//! the stamp not firing — would be invisible to the run-only corpus. This asserts
//! on the emitted IR instead: the module as codegen emitted it proves the read
//! was opened and its remainders are already unsigned; `O3` proves no signed
//! remainder and no nullable select survive.

use axle_codegen::OptLevel;

use super::ir_counts::accessor_calls;
use super::support::{emit_ir, function_body, raw_ir, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/lcg_nonneg_read.axle";

fn count(ir: &str, needle: &str) -> usize {
    ir.matches(needle).count()
}

#[test]
fn lcg_nonneg_read_stamps_unsigned_remainders_in_the_emitted_module() {
    let emitted = raw_ir(SAMPLE);

    // The read has no call left to carry a fact: it was opened into its guard.
    assert_eq!(
        accessor_calls(&emitted, "get"),
        0,
        "the `get(idx) ?? -1` read must be opened into its guard:\n{emitted}"
    );

    // The stamp fired, so codegen lowers both remainders unsigned before LLVM has
    // any say; a missing proof leaves the signed form behind.
    let main = function_body(&emitted, "main");
    assert_eq!(
        count(main, "srem "),
        0,
        "a proven non-negative remainder must not be lowered signed:\n{main}"
    );
    assert!(
        count(main, "urem ") > 0,
        "expected unsigned remainders from the non-negativity proof:\n{main}"
    );
}

#[test]
fn lcg_nonneg_read_folds_guard_and_nullable_at_o3() {
    let sample = workspace_root().join(SAMPLE);
    let o3 = emit_ir(&sample, OptLevel::O3).expect("O3 emit");

    // O3: the guard and the tagged-nullable select fold away, and every remainder
    // goes unsigned.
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
