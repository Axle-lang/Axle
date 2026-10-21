//! `-O3` IR guard for the loop-carried non-negativity elision.
//!
//! `hir_analyses::range` proves an LCG-derived index non-negative (`seed` stays
//! in `[0, 2147483647)`, and a non-negative dividend's remainder is
//! non-negative) and stamps the remainders whose operands both cannot be negative,
//! so codegen emits `urem` there; a remainder by `size()` stays signed, since
//! `size()` truncates an `i64` length and its sign is unproven. The `l.get(idx) ?? -1` read is
//! opened into the accessor's own guard (`hir_analyses::accessor_coalesce`), so
//! no call to `get` exists for an `assume(idx >= 0)` to sit at: the proof shows in
//! the unsigned remainder it produced.
//!
//! Both the naive (`O1`) and optimised (`O3`) builds exit `0`, so a regression —
//! the stamp not firing — would be invisible to the run-only corpus. This asserts
//! on the emitted IR instead: the module as codegen emitted it proves the read
//! was opened and the LCG remainder is already unsigned; `O3` proves no signed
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

    // The LCG's `% M` is proven non-negative and bounded, and `M = 2^31 - 1` is
    // Mersenne, so the remainder is the mask-and-shift fold and no `urem`
    // survives for it. The read's `% size64` keeps the signed form: `size()`
    // truncates an `i64` length, so nothing bounds the divisor's sign.
    let main = function_body(&emitted, "main");
    assert_eq!(
        count(main, "= urem "),
        0,
        "the LCG remainder must be the Mersenne fold, not a reciprocal `urem`:\n{main}"
    );
    assert!(
        main.contains("lshr i64 ") && main.contains("and i64 "),
        "the fold needs a logical shift and a mask:\n{main}"
    );
    assert_eq!(
        count(main, "= srem "),
        1,
        "the remainder by the unproven `size()` must stay signed:\n{main}"
    );
}

#[test]
fn lcg_nonneg_read_folds_guard_and_nullable_at_o3() {
    let sample = workspace_root().join(SAMPLE);
    let o3 = emit_ir(&sample, OptLevel::O3).expect("O3 emit");

    // O3: the guard and the tagged-nullable select fold away, and the `% size`
    // remainder goes unsigned: the list's growth is inlined, so LLVM sees the
    // length only ever grow from a non-negative start. The LCG remainder is the
    // Mersenne fold and carries none.
    assert_eq!(
        count(&o3, "coalesce.select"),
        0,
        "the `?? -1` nullable select must fold away at O3:\n{o3}"
    );
    assert_eq!(
        count(&o3, "= urem "),
        1,
        "the `% size` remainder must be unsigned at O3:\n{o3}"
    );
    assert_eq!(
        count(&o3, "= srem "),
        0,
        "no signed remainder may survive at O3:\n{o3}"
    );
}
