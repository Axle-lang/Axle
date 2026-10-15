//! IR-text guard for the re-entry rule of conditional-fault elision
//! (`relational::fault_lower`).
//!
//! A length guard `j < v.size()` established before a loop or a `try` is trusted
//! inside it only while nothing in the *whole* statement can shrink the
//! container: a loop body runs again after its last statement, and a handler runs
//! after any prefix of the protected block. Each pair differs by one statement.
//!
//!   * `*_covered` — the statement holds no mutation, so the guard survives and
//!     the bounded read retargets to the raw element, a bare load with no compare
//!     against the length.
//!   * `*_uncovered` — a `clear()` later in the loop body (or earlier in the
//!     protected block) invalidates the guard on re-entry, so the read keeps its
//!     checked form and the compare of its guard.
//!
//! The discriminating signal is the relative count of unproven reads in `probe`
//! ([`unproven_reads_in`]), read in the module codegen emitted so LLVM cannot
//! fold the guard behind the pass. Trusting the guard past the back edge makes the
//! uncovered sample fold too, the counts tie, and the assertion fails; the
//! runtime twins (`EXPECTED_EXIT` in the samples) show the same bug as a stale
//! read. The nullable box is no signal: an unproven `get(i) ?? d` is opened into
//! a ternary and builds none either. Compares are no signal either: the `throw`
//! of the uncovered `try` allocates an exception and compares the result to null.

use super::support::unproven_reads_in;

const READER: &str = "probe";

const LOOP_COVERED: &str =
    "tests/samples/compile_pass/optimize/fault_loop_carried_guard_covered.axle";
const LOOP_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/fault_loop_carried_guard_uncovered.axle";
const TRY_COVERED: &str =
    "tests/samples/compile_pass/optimize/fault_try_carried_guard_covered.axle";
const TRY_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/fault_try_carried_guard_uncovered.axle";

#[test]
fn fault_loop_guard_survives_only_a_body_that_never_shrinks_the_container() {
    let covered = unproven_reads_in(LOOP_COVERED, READER);
    let uncovered = unproven_reads_in(LOOP_UNCOVERED, READER);
    assert!(
        covered < uncovered,
        "a loop that cannot shrink the container keeps the outer guard; one that can \
         must re-check on every iteration: covered unproven reads = {covered}, uncovered \
         unproven reads = {uncovered}"
    );
}

#[test]
fn fault_try_guard_survives_only_a_block_that_never_shrinks_the_container() {
    let covered = unproven_reads_in(TRY_COVERED, READER);
    let uncovered = unproven_reads_in(TRY_UNCOVERED, READER);
    assert!(
        covered < uncovered,
        "a handler keeps the entry guard only if the protected block cannot shrink the \
         container: covered unproven reads = {covered}, uncovered unproven reads = {uncovered}"
    );
}
