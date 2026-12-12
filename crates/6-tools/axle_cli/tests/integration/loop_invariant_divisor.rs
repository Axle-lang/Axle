//! IR + run guard for the loop-invariant runtime-divisor magic-multiply.
//!
//! `hir_analyses::loop_invariant_divisor` stamps the `/` `%` whose divisor is
//! invariant in its loop; `ops::magic_div` lowers each — at `-O ≥ 1` only — to
//! a call to the pure `axle_sdiv_magic` prep plus a mulhi/shift sequence LLVM's
//! LICM hoists out of the loop. Both the naive (`O1`) and optimised (`O2`)
//! builds must compute the same result, so a regression (the stamp not firing,
//! the magic miscomputing) would be invisible to the run-only corpus. This
//! asserts on the emitted IR at both levels instead: `O2` must reach the magic
//! prep (the whole feature), `O1` must not (it is gated off, where LICM cannot
//! hoist the prep and it would be a per-iteration loss).

use axle_common::abi::symbol;
use axle_common::target::Target;

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/loop_invariant_divisor.axle";
const VARIANT_SAMPLE: &str = "tests/samples/compile_pass/optimize/loop_variant_divisor.axle";

fn count(ir: &str, needle: &str) -> usize {
    ir.matches(needle).count()
}

/// Is the magic-divisor leaf call enabled on the host running this test?
///
/// Mirrors `CodegenOptions::runtime_div_magic_ok` (built in
/// `compiler::pipeline`) by reading the **same** [`Target::host`] rather
/// than restating the platform as a `cfg!`, so the two cannot drift: the leaf
/// returns `{ i64, i64 }`, which SysV / AAPCS hand back in a register pair but
/// the x86-64 Windows C ABI returns through a hidden `sret` pointer — codegen
/// has no `sret` path, so the whole feature is off on Win64.
///
/// The tests below therefore assert the *opposite* fact where it is off,
/// instead of skipping: a silent skip on Windows is what let this guard sit
/// red, asserting a feature the target had deliberately disabled.
fn magic_enabled_on_host() -> bool {
    !Target::host().is_windows()
}

#[test]
fn loop_invariant_divisor_uses_magic_at_o2_not_o0() {
    let sample = workspace_root().join(SAMPLE);
    let o1 = emit_ir(&sample, OptLevel::O1).expect("O1 emit");
    let o2 = emit_ir(&sample, OptLevel::O2).expect("O2 emit");
    let magic = format!("@{}", symbol::SDIV_MAGIC);

    if magic_enabled_on_host() {
        // O2: the stamped, non-constant loop-invariant divisors of `hot` reach
        // the magic prep. Without the feature they would stay a hardware
        // `sdiv`/`srem` and this call would never appear.
        assert!(
            count(&o2, &magic) > 0,
            "a stamped loop-invariant divisor must lower to `axle_sdiv_magic` at O2:\n{o2}"
        );
    } else {
        // Win64: the ABI gate is off, so the magic must appear at NO level —
        // and the divisions must still be there as hardware `sdiv` / `srem`.
        // That second half is what keeps this arm from passing vacuously on a
        // build where the sample stopped dividing at all.
        assert_eq!(
            count(&o2, &magic),
            0,
            "the magic leaf is ABI-gated off on this target, so O2 must not call it:\n{o2}"
        );
        assert!(
            count(&o2, "sdiv") > 0 && count(&o2, "srem") > 0,
            "with the magic gated off the divisions must remain hardware idiv:\n{o2}"
        );
    }

    // O1 is gated off on every target: the pipeline runs no LICM, so the prep
    // must not be emitted (it would be a per-iteration division-bearing call,
    // a net loss).
    assert_eq!(
        count(&o1, &magic),
        0,
        "the magic prep must be gated off at O1:\n{o1}"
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
    //
    // Note this assertion is **vacuous on a target where the magic is ABI-gated
    // off** (see `magic_enabled_on_host`): with no magic emitted anywhere, zero
    // is what a broken stamp would produce too. It is a real guard only on
    // SysV / AAPCS hosts, which is where CI must exercise it.
    let sample = workspace_root().join(VARIANT_SAMPLE);
    let o2 = emit_ir(&sample, OptLevel::O2).expect("O2 emit");
    assert_eq!(
        count(&o2, &format!("@{}", symbol::SDIV_MAGIC)),
        0,
        "a loop-variant divisor must keep its hardware idiv (no magic prep):\n{o2}"
    );
}
