//! IR-shape guard for the `INT_MIN / -1` clause of the signed division guard.
//!
//! The overflow shape needs a dividend that can be `INT_MIN` **and** a divisor
//! that can be `-1`, so one operand proven `>= 0` makes it impossible and the
//! guard keeps the zero-divisor compare alone. The witness is the label the
//! clause's compare carries: present with no proof, absent with one, and the
//! zero compare present in all three.

use axle_codegen::OptLevel;

use axle_codegen_lowering::labels;

use super::support::{emit_ir, workspace_root};

const DIVIDEND: &str =
    "tests/samples/compile_pass/optimize/signed_div_nonneg_dividend_keeps_zero_clause.axle";
const DIVISOR: &str =
    "tests/samples/compile_pass/optimize/signed_div_nonneg_divisor_keeps_zero_clause.axle";
const UNPROVEN: &str =
    "tests/samples/compile_pass/optimize/signed_div_unproven_operands_keep_overflow_clause.axle";

fn o1(sample: &str) -> String {
    emit_ir(&workspace_root().join(sample), OptLevel::O1).expect("O1 emit")
}

/// A dividend proven `>= 0` drops the overflow clause and keeps the zero one.
#[test]
fn test_nonneg_dividend_drops_the_overflow_clause_and_keeps_the_zero_clause() {
    let ir = o1(DIVIDEND);
    assert!(
        ir.contains(labels::LL_SDIV_GUARD_RZERO),
        "the divisor may be zero:
{ir}"
    );
    assert!(
        !ir.contains(labels::LL_SDIV_GUARD_RNEG1) && !ir.contains(labels::LL_SDIV_GUARD_LMIN),
        "a non-negative dividend is never INT_MIN:
{ir}"
    );
}

/// A divisor proven `>= 0` is never `-1`.
#[test]
fn test_nonneg_divisor_drops_the_overflow_clause_and_keeps_the_zero_clause() {
    let ir = o1(DIVISOR);
    assert!(
        ir.contains(labels::LL_SDIV_GUARD_RZERO),
        "the divisor may be zero:
{ir}"
    );
    assert!(
        !ir.contains(labels::LL_SDIV_GUARD_RNEG1) && !ir.contains(labels::LL_SDIV_GUARD_LMIN),
        "a non-negative divisor is never -1:
{ir}"
    );
}

/// Non-vacuity: with no operand proven, the full guard is still emitted.
#[test]
fn test_unproven_operands_keep_the_overflow_clause() {
    let ir = o1(UNPROVEN);
    assert!(
        ir.contains(labels::LL_SDIV_GUARD_RNEG1) && ir.contains(labels::LL_SDIV_GUARD_LMIN),
        "neither operand is proven, so INT_MIN / -1 stays guarded:
{ir}"
    );
}
