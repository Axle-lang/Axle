//! IR-text guard for a counter stepped by an operator
//! (`hir_analyses::relational::graph::seed::literal_step`).
//!
//! `n++`, `n--`, `n += 1` and `n -= 1` change `n` by a constant, the same fact
//! `n = n + 1` states. Read as a step, the solver shifts `n`'s bounds by it and the
//! class keeps `n <= items.length` across the increment; read as an opaque write,
//! the write kills every relation naming `n` and a method that steps it withdraws
//! the invariant for the whole class. The pair:
//!
//!   * `relational_counter_step_covered.axle` — a guarded push and a drain that
//!     decrements under `n > 0`.
//!   * `relational_counter_step_uncovered.axle` — a decrement with no lower guard.
//!
//! Read at O1 by the bounds trap's call: it is either emitted or not. Without the
//! step the covered sample keeps its traps; the control keeps one either way, which
//! stops the assertion from passing on a build that removes every bounds check.
//!
//! The step is taken in the counter's own width, so two more controls keep their
//! trap because the sum wraps:
//!
//!   * `relational_counter_step_wrap_unsigned_uncovered.axle` — `u32 n--` from 0.
//!   * `relational_counter_step_wrap_narrow_uncovered.axle` — `i8 i++` from 127.
//!
//! Each also runs (`EXPECTED_EXIT: 1`), so a guard removed in error shows as a
//! missing abort and not only as a missing call.

use axle_codegen::OptLevel;

use super::support::bounds_traps_at;

const COVERED: &str = "tests/samples/compile_pass/optimize/relational_counter_step_covered.axle";
const UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_counter_step_uncovered.axle";

#[test]
fn test_operator_steps_keep_the_counter_relation_so_its_accesses_need_no_guard() {
    let covered = bounds_traps_at(COVERED, OptLevel::O1);
    assert_eq!(
        covered, 0,
        "a counter stepped by `++` / `--` under its guards stays within the buffer, so \
         `items[n]` needs no bounds trap: {covered} left"
    );
}

const WRAP_UNSIGNED: &str =
    "tests/samples/compile_pass/optimize/relational_counter_step_wrap_unsigned_uncovered.axle";
const WRAP_NARROW: &str =
    "tests/samples/compile_pass/optimize/relational_counter_step_wrap_narrow_uncovered.axle";

#[test]
fn test_unsigned_decrement_from_zero_keeps_the_trap() {
    let traps = bounds_traps_at(WRAP_UNSIGNED, OptLevel::O1);
    assert!(
        traps > 0,
        "`n--` on a `u32` that is 0 leaves the type's maximum, so the relation `n < 4` \
         does not carry over to `data[n]` and the read must keep its trap"
    );
}

#[test]
fn test_narrow_increment_past_the_maximum_keeps_the_trap() {
    let traps = bounds_traps_at(WRAP_NARROW, OptLevel::O1);
    assert!(
        traps > 0,
        "`i++` on an `i8` that is 127 leaves -128, so `i == 128` is false and the read \
         of `big[i]` must keep its trap"
    );
}

#[test]
fn test_unguarded_decrement_keeps_the_trap() {
    let uncovered = bounds_traps_at(UNCOVERED, OptLevel::O1);
    assert!(
        uncovered > 0,
        "a decrement with no lower guard can leave `n` below zero, so the read must \
         keep its trap - without this half the covered assertion would also pass on \
         a build that removes every bounds check"
    );
}
