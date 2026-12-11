//! IR-text guard for the late `ArrayCountCheck` downgrade
//! (`axle_sema_passes::hir_analyses::array_count_check_downgrade`).
//!
//! `ArrayCountCheck` is documented as downgraded when the element count is
//! *provably* non-negative, but the routing that decides it runs long before any
//! interval analysis, so a non-negative **literal** was the only evidence in
//! existence at that point. Every `new T[n]` whose count was an expression
//! therefore kept a compare, a branch and a panic block, however tightly bounded
//! `n` was.
//!
//! The pair:
//!
//!   * `new_array_count_bounded_covered.axle` — the count is masked into
//!     `[0, 1023]`, which the interval pass records, so the guard goes.
//!   * `new_array_count_bounded_unproven.axle` — the count comes off a call, and no
//!     analysis carries a bound out of a function, so the guard stays.
//!
//! Read at O1 on the absolute count, because the guard is either emitted or not
//! and there is exactly one allocation per sample. Without the downgrade both
//! samples carry the compare and the covered assertion fails — the
//! fail-without-fix property.
//!
//! The two samples allocate the same 1024 slots and exit 0 either way: what the
//! pair separates is what can be *proven*, never what is computed.

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const COVERED: &str = "tests/samples/compile_pass/optimize/new_array_count_bounded_covered.axle";
const UNPROVEN: &str = "tests/samples/compile_pass/optimize/new_array_count_bounded_unproven.axle";
/// A buffer bound twice from literal counts, so the allocations' own size
/// arithmetic folds to constants and the release goes through the dispatcher that
/// recomputes the total: every checked multiply left in the module is a *free*'s.
const FREED: &str =
    "tests/samples/compile_pass/optimize/dynamic_array_rebound_released_through_dispatcher.axle";

/// The emitted module at O1.
fn module(sample: &str) -> String {
    let path = workspace_root().join(sample);
    emit_ir(&path, OptLevel::O1).unwrap_or_else(|e| panic!("emit {sample}: {e}"))
}

/// `count < 0` compares left in the emitted module. Counted by the label rather
/// than by the `icmp` alone, since LLVM suffixes a repeated label
/// (`arr.size.cmp`, `arr.size.cmp3`, …) and the bare name would find only one.
fn count_guards(sample: &str) -> usize {
    module(sample)
        .lines()
        .filter(|l| l.contains("%arr.size.cmp") && l.contains("= icmp"))
        .count()
}

/// Checked-multiply intrinsics left in the emitted module — the size-overflow
/// half of the pair.
fn size_overflow_guards(sample: &str) -> usize {
    module(sample).matches("umul.with.overflow").count()
}

#[test]
fn test_new_array_count_proven_nonnegative_drops_its_guard() {
    let covered = count_guards(COVERED);
    assert_eq!(
        covered, 0,
        "a count the interval pass proved in `[0, 1023]` must not keep a \
         `count < 0` compare: {covered} left"
    );
}

#[test]
fn test_new_array_count_unproven_keeps_its_guard() {
    let unproven = count_guards(UNPROVEN);
    assert!(
        unproven > 0,
        "a count no analysis bounds must keep its `count < 0` compare — without \
         this half the covered assertion would also pass on a pass that never ran"
    );
}

/// The size arithmetic's own guard, which is a **different** fact from the sign.
///
/// A negative count is caught by the compare; a count too large is caught by the
/// checked product. Non-negativity alone cannot discharge the second — it is what
/// makes the product's unsigned reading meaningful in the first place — so the
/// ceiling is what does: once `ceiling * sizeof(T) + header` fits, no total the
/// run can compute overflows.
///
/// The two must be separable, and this is where that is pinned: the covered
/// sample loses **both** (its count is masked into `[0, 1023]`, a floor and a
/// ceiling), the control keeps both.
#[test]
fn test_new_array_size_overflow_guard_goes_with_a_proven_ceiling() {
    assert_eq!(
        size_overflow_guards(COVERED),
        0,
        "a count proven at most 1023 cannot overflow `count * 8 + header`, so the \
         checked multiply is dead weight"
    );
    assert!(
        size_overflow_guards(UNPROVEN) > 0,
        "a count with no ceiling must keep its checked multiply — without this half \
         the assertion above would pass on a pass that never ran"
    );
}

/// The teardown's own size arithmetic, which is a **third** fact from the two
/// above.
///
/// A dynamic `T[]` release that reports its size recomputes
/// `capacity * sizeof(T) + header` from the buffer's own header. Were that
/// recomputation to carry the checked pair, a function with two returns would
/// emit three. It would guard against a product that cannot exist: the capacity
/// is in the header because an allocation put it there, and that allocation
/// computed this same total with this same formula and trapped rather than
/// wrap. An ordinary build recomputes nothing at all.
///
/// Counted on a sample whose allocation folds to a literal, so nothing else in
/// the module can emit one. The `UNPROVEN` half is what keeps the assertion
/// from passing on a compiler that emits no checked multiply at all.
#[test]
fn test_dynamic_array_free_recomputes_its_size_without_a_guard() {
    let freed = size_overflow_guards(FREED);
    assert_eq!(
        freed, 0,
        "releasing a buffer whose header a completed allocation wrote cannot \
         overflow the total that allocation already proved: {freed} left"
    );
    assert!(
        size_overflow_guards(UNPROVEN) > 0,
        "a count with no ceiling must keep its checked multiply — without this \
         half the assertion above would pass on a compiler that emits none"
    );
}
