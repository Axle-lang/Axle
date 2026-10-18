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
//!   * `float_divisor_masked_cast_proven.axle` — `a / (((n & 255) + 1) as f64)`,
//!     non-zero because `range` bounds the integer operand to `[1, 256]`, with
//!     `float_divisor_unbounded_cast_keeps_guard.axle` (`(n + 1) as f64`) as its
//!     control.
//!
//!   * `float_divisor_compound_proven.axle` — `y /= a` after `if (a > 0.0)`, with
//!     `float_divisor_compound_unproven_keeps_guard.axle` (`y /= a - 63.0`) as its
//!     control: the compound division carries the same proof as the binary one.
//!
//!   * `float_divisor_<shape>_keeps_guard.axle` — one sample per control shape in
//!     which a proof made earlier does not hold where the division runs: a
//!     `do`/`while` body, a `for` update, a `catch` handler, a `defer` body, a
//!     `match` arm, a ternary arm and a narrowing cast. Each also traps when run
//!     (`EXPECTED_EXIT: 1`), which is the behavioural half of the same claim.
//!
//! Read at O1 by the guard's block label: it is either emitted or not, and the
//! samples hold no other float division. The proven sample keeps the guards of
//! every divisor but the literal (already a constant to codegen) when the pass
//! is absent, so its assertion fails then. The control and the shape samples keep
//! those assertions from passing on a pass that removes every guard.

use axle_codegen::{labels, OptLevel};

use super::support::ir_at;

const PROVEN: &str = "tests/samples/compile_pass/optimize/float_divisor_proven_nonzero.axle";
const UNPROVEN: &str =
    "tests/samples/compile_pass/optimize/float_divisor_unproven_keeps_guard.axle";
const MASKED_CAST: &str =
    "tests/samples/compile_pass/optimize/float_divisor_masked_cast_proven.axle";
const UNBOUNDED_CAST: &str =
    "tests/samples/compile_pass/optimize/float_divisor_unbounded_cast_keeps_guard.axle";
const COMPOUND_PROVEN: &str =
    "tests/samples/compile_pass/optimize/float_divisor_compound_proven.axle";
const COMPOUND_UNPROVEN: &str =
    "tests/samples/compile_pass/optimize/float_divisor_compound_unproven_keeps_guard.axle";

/// Samples whose divisor is non-zero only where an earlier proof was made, with
/// the shape that carries the division away from that proof.
const KEEPS_GUARD_SHAPES: [(&str, &str); 7] = [
    (
        "do-while body",
        "tests/samples/compile_pass/optimize/float_divisor_do_while_keeps_guard.axle",
    ),
    (
        "for update",
        "tests/samples/compile_pass/optimize/float_divisor_for_update_keeps_guard.axle",
    ),
    (
        "catch handler",
        "tests/samples/compile_pass/optimize/float_divisor_catch_keeps_guard.axle",
    ),
    (
        "defer body",
        "tests/samples/compile_pass/optimize/float_divisor_defer_keeps_guard.axle",
    ),
    (
        "match arm",
        "tests/samples/compile_pass/optimize/float_divisor_match_arm_keeps_guard.axle",
    ),
    (
        "ternary arm",
        "tests/samples/compile_pass/optimize/float_divisor_ternary_arm_keeps_guard.axle",
    ),
    (
        "narrowing cast",
        "tests/samples/compile_pass/optimize/float_divisor_narrowing_keeps_guard.axle",
    ),
];

/// Zero-divisor compares left in the emitted module at O1.
fn zero_divisor_guards(sample: &str) -> usize {
    ir_at(sample, OptLevel::O1)
        .lines()
        .filter(|l| l.contains(labels::LL_FDIV_GUARD_RZERO) && l.contains("= fcmp"))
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
fn test_float_division_through_a_control_shape_that_voids_the_proof_keeps_its_guard() {
    for (shape, sample) in KEEPS_GUARD_SHAPES {
        let guards = zero_divisor_guards(sample);
        assert!(
            guards > 0,
            "a division in a {shape} the earlier proof does not reach must keep its zero \
             compare"
        );
    }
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

#[test]
fn test_float_division_by_a_cast_of_a_range_bounded_integer_drops_its_guard() {
    let proven = zero_divisor_guards(MASKED_CAST);
    assert_eq!(
        proven, 0,
        "an integer `range` bounds to [1, 256] converts to a float that is never zero, so \
         its division must not keep the zero compare: {proven} left"
    );
}

#[test]
fn test_float_division_by_a_cast_of_an_unbounded_integer_keeps_its_guard() {
    let unbounded = zero_divisor_guards(UNBOUNDED_CAST);
    assert!(
        unbounded > 0,
        "`n + 1` can be zero, so no range makes its float conversion non-zero and the \
         division must keep its compare — without this half the proven assertion would \
         also pass on a pass that removed every guard"
    );
}

#[test]
fn test_float_compound_division_by_a_proven_nonzero_divisor_drops_its_guard() {
    let proven = zero_divisor_guards(COMPOUND_PROVEN);
    assert_eq!(
        proven, 0,
        "`y /= a` under `a > 0.0` must carry the divisor proof a stand-alone \
         `y / a` does: {proven} zero compare(s) left"
    );
}

#[test]
fn test_float_compound_division_by_an_unproven_divisor_keeps_its_guard() {
    let unproven = zero_divisor_guards(COMPOUND_UNPROVEN);
    assert!(
        unproven > 0,
        "a compound whose divisor no rule proves must keep its zero compare — \
         without this half the proven assertion would also pass on a lowering \
         that dropped every guard"
    );
}
