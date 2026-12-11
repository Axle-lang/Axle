//! IR-shape guard for the divisor-zero trap on the nonneg→unsigned
//! `/`/`%` path.
//!
//! `crates/3-codegen/axle_codegen_lowering/src/ops/arith.rs` selects
//! `udiv`/`urem` when sema's `hir_analyses::range` proves BOTH `Div`/`Mod`
//! operands `>= 0`, because the unsigned form has no `INT_MIN / -1`
//! overflow shape. That reasoning covers the *overflow* clause of the
//! divisor guard and nothing else: **`>= 0` does not imply `!= 0`**, and
//! `udiv x, 0` is exactly as much poison as `sdiv x, 0`. So the unsigned
//! selection must keep the `r == 0` clause and drop only the signed
//! overflow clause.
//!
//! [`nonneg_div_zero_guard.axle`] divides by a `for`-of induction variable
//! over `0..3` — proven `[0, 2]`, hence non-negative, hence taking the
//! unsigned path, yet `0` on the first iteration. Both facts must show in
//! the IR at once: the `udiv` opcode (the optimization survives) and the
//! zero-divisor compare feeding the panic block (the trap survives). The
//! twin `nonneg_div_pow2` module owns the other half of the contract — a
//! *constant* non-zero divisor is provably guard-free and must emit no
//! compare at all.

use axle_codegen::OptLevel;

use axle_codegen_lowering::labels;

use super::support::{emit_ir, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/nonneg_div_zero_guard.axle";
const POW2_SAMPLE: &str = "tests/samples/compile_pass/optimize/nonneg_div_pow2.axle";

/// A divisor proven non-negative but not proven non-zero takes the
/// unsigned `udiv` and MUST keep its zero-divisor guard: the compare, the
/// branch to the panic block, and the diverging `axle_panic_msg` call.
/// Losing any of them lets `udiv x, 0` reach LLVM and fold the whole
/// caller to poison.
#[test]
fn nonneg_maybe_zero_divisor_keeps_zero_guard() {
    let sample = workspace_root().join(SAMPLE);
    let o1 = emit_ir(&sample, OptLevel::O1).expect("O1 emit");
    assert!(
        o1.contains("udiv"),
        "a proven-non-negative dividend/divisor pair must still select the unsigned \
         `udiv` — the guard fix must not cost the unsigned selection:\n{o1}"
    );
    assert!(
        o1.contains(labels::LL_UDIV_GUARD_RZERO),
        "a non-constant divisor proven only `>= 0` may be `0` at run time, so the \
         unsigned path must emit the zero-divisor compare:\n{o1}"
    );
    assert!(
        o1.contains(labels::LL_UDIV_GUARD_PANIC) && o1.contains("axle_panic_msg"),
        "the unsigned zero-divisor compare must branch to a panic block that diverges \
         through `axle_panic_msg`:\n{o1}"
    );
}

/// The unsigned guard carries the zero clause ALONE: `udiv`/`urem` have no
/// `INT_MIN / -1` overflow shape, so none of the signed guard's three extra
/// compares (`r == -1`, `l == INT_MIN`, their `and`) may appear. This is
/// what keeps the unsigned selection worth taking — one compare, not four.
#[test]
fn nonneg_zero_guard_omits_the_signed_overflow_clause() {
    let sample = workspace_root().join(SAMPLE);
    let o1 = emit_ir(&sample, OptLevel::O1).expect("O1 emit");
    assert!(
        !o1.contains(labels::LL_SDIV_GUARD_RNEG1) && !o1.contains(labels::LL_SDIV_GUARD_LMIN),
        "the unsigned path has no `INT_MIN / -1` overflow shape, so its guard must not \
         emit the signed overflow clause:\n{o1}"
    );
}

/// The complement that proves the guard is not emitted blindly: a
/// *constant* non-zero divisor (the literal `16`) is provably safe, so the
/// strength-reduced `lshr`/`and` form carries no divisor compare and no
/// panic block at all.
#[test]
fn nonneg_const_divisor_emits_no_zero_guard() {
    let sample = workspace_root().join(POW2_SAMPLE);
    let o1 = emit_ir(&sample, OptLevel::O1).expect("O1 emit");
    assert!(
        !o1.contains(labels::LL_UDIV_GUARD_RZERO),
        "a constant non-zero divisor rules the zero shape out, so no divisor compare \
         may be emitted:\n{o1}"
    );
    assert!(
        !o1.contains(labels::LL_UDIV_GUARD_PANIC),
        "a constant non-zero divisor must emit no divisor panic block:\n{o1}"
    );
}
