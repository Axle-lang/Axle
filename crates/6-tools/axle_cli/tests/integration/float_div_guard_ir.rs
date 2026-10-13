//! IR-text guard for the float divisor elision
//! (`axle_sema::hir_analyses::float_divisor`).
//!
//! Codegen guards a float `/` with an `fcmp oeq divisor, 0.0` and a panic edge
//! unless sema stamped the divisor as not `±0.0`. The pair:
//!
//!   * `float_divisor_proven_nonzero.axle` — four divisions, each with a divisor
//!     one of the pass's rules proves non-zero: a literal, a dominating
//!     comparison, an integer converted after a positivity test, a positive sum.
//!   * `float_divisor_unproven_keeps_guard.axle` — a difference of two floats,
//!     non-zero at run time but not provably so.
//!
//! Read at O1 by the guard's block label: it is either emitted or not, and the
//! samples hold no other float division. Without the pass the proven sample
//! keeps three guards (the literal divisor is already a constant to codegen) and
//! the first assertion fails — the fail-without-fix property; the control keeps the assertion from passing on a pass that removes
//! every guard.

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const PROVEN: &str = "tests/samples/compile_pass/optimize/float_divisor_proven_nonzero.axle";
const UNPROVEN: &str =
    "tests/samples/compile_pass/optimize/float_divisor_unproven_keeps_guard.axle";

/// Zero-divisor compares left in the emitted module at O1.
fn zero_divisor_guards(sample: &str) -> usize {
    let path = workspace_root().join(sample);
    emit_ir(&path, OptLevel::O1)
        .unwrap_or_else(|e| panic!("emit {sample}: {e}"))
        .lines()
        .filter(|l| l.contains("fdiv.guard.rzero") && l.contains("= fcmp"))
        .count()
}

#[test]
fn test_float_division_by_a_proven_nonzero_divisor_drops_its_guard() {
    let proven = zero_divisor_guards(PROVEN);
    assert_eq!(
        proven, 0,
        "a divisor a literal, a dominating comparison, an integer cast or a positive \
         sum shows non-zero must not keep its zero compare: {proven} left"
    );
}

#[test]
fn test_float_division_by_an_unproven_divisor_keeps_its_guard() {
    let unproven = zero_divisor_guards(UNPROVEN);
    assert!(
        unproven > 0,
        "a divisor no rule proves must keep its zero compare — without this half the \
         proven assertion would also pass on a pass that never emitted a guard"
    );
}
