//! IR + run guard for the loop-invariant runtime-divisor magic-multiply.
//!
//! `hir_analyses::loop_invariant_divisor` stamps the `/` `%` whose divisor is
//! invariant in its loop; `ops::magic_div` lowers each — at `-O ≥ 1` only — to
//! a call to the pure `axle_sdiv_magic` prep plus a mulhi/shift sequence LLVM's
//! LICM hoists out of the loop. Both the naive (`O0`) and optimised (`O2`)
//! builds must compute the same result, so a regression (the stamp not firing,
//! the magic miscomputing) would be invisible to the run-only corpus. This
//! asserts on the emitted IR at both levels instead: `O2` must reach the magic
//! prep (the whole feature), `O0` must not (it is gated off, where LICM cannot
//! hoist the prep and it would be a per-iteration loss).

use super::support::{emit_ir, workspace_root};
use axle_codegen::OptLevel;

const SAMPLE: &str = "tests/samples/compile_pass/optimize/loop_invariant_divisor.axle";
const VARIANT_SAMPLE: &str = "tests/samples/compile_pass/optimize/loop_variant_divisor.axle";

fn count(ir: &str, needle: &str) -> usize {
    ir.matches(needle).count()
}

#[test]
fn loop_invariant_divisor_uses_magic_at_o2_not_o0() {
    let sample = workspace_root().join(SAMPLE);
    let o0 = emit_ir(&sample, OptLevel::O0).expect("O0 emit");
    let o2 = emit_ir(&sample, OptLevel::O2).expect("O2 emit");

    // O2: the stamped, non-constant loop-invariant divisors of `hot` reach the
    // magic prep. Without the feature they would stay a hardware `sdiv`/`srem`
    // and this call would never appear.
    assert!(
        count(&o2, "@axle_sdiv_magic") > 0,
        "a stamped loop-invariant divisor must lower to `axle_sdiv_magic` at O2:\n{o2}"
    );

    // O0: gated off — the pipeline runs no LICM, so the prep must not be
    // emitted (it would be a per-iteration division-bearing call, a net loss).
    assert_eq!(
        count(&o0, "@axle_sdiv_magic"),
        0,
        "the magic prep must be gated off at O0:\n{o0}"
    );
}

#[test]
fn loop_variant_divisor_stays_idiv() {
    // A divisor that changes every iteration must NOT be stamped — otherwise
    // it becomes a per-iteration call to the (unhoistable) magic prep, far
    // slower than the `idiv`. Covers the three write paths the loop body alone
    // does not show: a C-`for` update clause, a `for-of` binding, and an
    // in-loop `let`. Without the fix, every one of these would be stamped and
    // this count would be non-zero at O2.
    let sample = workspace_root().join(VARIANT_SAMPLE);
    let o2 = emit_ir(&sample, OptLevel::O2).expect("O2 emit");
    assert_eq!(
        count(&o2, "@axle_sdiv_magic"),
        0,
        "a loop-variant divisor must keep its hardware idiv (no magic prep):\n{o2}"
    );
}
