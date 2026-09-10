//! IR-shape guard for nonneg-driven `/`/`%` power-of-two strength reduction.
//!
//! `crates/3-codegen/axle_codegen/src/hir_codegen/ops/arith.rs` reads sema's
//! `hir_analyses::range`-stamped `HirProgram::nonneg_values`: when BOTH the
//! `Div`/`Mod` dividend and divisor are proven `>= 0`, it selects
//! `ScalarSignedness::Unsigned` for the op, so `ops::const_div`'s
//! constant-divisor strength reduction takes the plain unsigned branch — a
//! positive power-of-two divisor lowers straight to `lshr`/`and`, with no
//! sign-correction.
//!
//! A `sdiv`/`srem` opcode never survives in this compiler for a
//! compile-time-constant divisor at any opt level: `const_div`'s strength
//! reduction fires unconditionally on any constant divisor, so the
//! discriminating signal between the proven-nonneg and the maybe-negative
//! path is not "does `sdiv` appear" but "does the sign-correcting `ashr`
//! bias survive" — the signed power-of-two path emits
//! `ashr`/`lshr`/`add`/`ashr` (division) or the same plus `shl`/`sub`
//! (remainder) to round toward zero, while the unsigned path is bare
//! `lshr` / `and`.
//!
//! [`nonneg_div_pow2.axle`] divides/mods a `for`-of induction variable
//! (proven `[0, 1023]`) by the literal `16`: both operands are proven
//! non-negative, so codegen must emit the bare `lshr`/`and` form and never
//! the `ashr` sign-correction. [`nonneg_div_pow2_control.axle`] divides/mods
//! an unconstrained `i32` parameter (always ⊤ — a function parameter carries
//! no non-negativity proof) called with a genuinely negative argument: the
//! sign-correcting `ashr` bias must survive, and — the soundness check — the
//! truncating-toward-zero result must still be exactly correct.

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const NONNEG_SAMPLE: &str = "tests/samples/compile_pass/optimize/nonneg_div_pow2.axle";
const CONTROL_SAMPLE: &str = "tests/samples/compile_pass/optimize/nonneg_div_pow2_control.axle";

/// A proven-non-negative dividend divided/modded by the power-of-two
/// literal `16` must lower to the bare `lshr`/`and` form — no `ashr`
/// sign-correction, since the round-toward-zero bias is unnecessary once
/// the dividend is known `>= 0`.
#[test]
fn nonneg_div_pow2_lowers_to_bare_shift_and_mask() {
    let sample = workspace_root().join(NONNEG_SAMPLE);
    let o1 = emit_ir(&sample, OptLevel::O1).expect("O1 emit");
    assert!(
        o1.contains("lshr"),
        "a proven-non-negative dividend divided by 16 must emit `lshr`:\n{o1}"
    );
    assert!(
        o1.contains("= and i"),
        "a proven-non-negative dividend modded by 16 must emit a bare `and` mask:\n{o1}"
    );
    assert!(
        !o1.contains("ashr"),
        "a proven-non-negative dividend must never need the signed sign-correction `ashr`:\n{o1}"
    );
}

/// A function parameter carries no non-negativity proof (sema's per-function
/// range analysis is not interprocedural), so the same `/16`/`%16` shape
/// keeps the signed, sign-correcting bias sequence — its `ashr` is the
/// tell. Called with a negative argument, the reduction must still be
/// exact (checked by the sample's own `compile_pass` assertions).
#[test]
fn nonneg_div_pow2_control_keeps_signed_bias() {
    let sample = workspace_root().join(CONTROL_SAMPLE);
    let o1 = emit_ir(&sample, OptLevel::O1).expect("O1 emit");
    assert!(
        o1.contains("ashr"),
        "an unproven (parameter) dividend divided/modded by 16 must keep the signed \
         sign-correcting `ashr` bias:\n{o1}"
    );
}
