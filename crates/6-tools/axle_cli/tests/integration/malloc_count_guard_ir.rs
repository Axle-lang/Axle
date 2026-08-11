//! IR-text guard for the late `MallocRuntimeCheck` downgrade
//! (`axle_sema::hir_analyses::malloc_check_downgrade`).
//!
//! `MallocRuntimeCheck` is documented as downgraded when the element count is
//! *provably* non-negative, but the routing that decides it runs long before any
//! interval analysis, so a non-negative **literal** was the only evidence in
//! existence at that point. Every `malloc<T>(n)` whose count was an expression
//! therefore kept a compare, a branch and a panic block, however tightly bounded
//! `n` was.
//!
//! The pair:
//!
//!   * `malloc_count_bounded_covered.axle` — the count is masked into
//!     `[0, 1023]`, which the interval pass records, so the guard goes.
//!   * `malloc_count_bounded_unproven.axle` — the count comes off a call, and no
//!     analysis carries a bound out of a function, so the guard stays.
//!
//! Read at O0 on the absolute count, because the guard is either emitted or not
//! and there is exactly one allocation per sample. Without the downgrade both
//! samples carry the compare and the covered assertion fails — the
//! fail-without-fix property.
//!
//! The two samples allocate the same 1024 slots and exit 0 either way: what the
//! pair separates is what can be *proven*, never what is computed.

use super::support::{emit_ir, workspace_root};
use axle_codegen::OptLevel;

const COVERED: &str = "tests/samples/compile_pass/optimize/malloc_count_bounded_covered.axle";
const UNPROVEN: &str = "tests/samples/compile_pass/optimize/malloc_count_bounded_unproven.axle";

/// `count < 0` compares left in the emitted module. Counted by the label rather
/// than by the `icmp` alone, since LLVM suffixes a repeated label
/// (`arr.size.cmp`, `arr.size.cmp3`, …) and the bare name would find only one.
fn count_guards(sample: &str) -> usize {
    let path = workspace_root().join(sample);
    let ir = emit_ir(&path, OptLevel::O0).unwrap_or_else(|e| panic!("emit {sample}: {e}"));
    ir.lines()
        .filter(|l| l.contains("%arr.size.cmp") && l.contains("= icmp"))
        .count()
}

#[test]
fn test_malloc_count_proven_nonnegative_drops_its_guard() {
    let covered = count_guards(COVERED);
    assert_eq!(
        covered, 0,
        "a count the interval pass proved in `[0, 1023]` must not keep a \
         `count < 0` compare: {covered} left"
    );
}

#[test]
fn test_malloc_count_unproven_keeps_its_guard() {
    let unproven = count_guards(UNPROVEN);
    assert!(
        unproven > 0,
        "a count no analysis bounds must keep its `count < 0` compare — without \
         this half the covered assertion would also pass on a pass that never ran"
    );
}
