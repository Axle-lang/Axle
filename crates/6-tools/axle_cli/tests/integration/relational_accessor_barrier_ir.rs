//! IR-text guards for two relational-engine recognition rules whose only current
//! witness is a hand-built sema unit test.
//!
//! **Rule 1 — a length accessor needs a real receiver.** A call site's size
//! actual `recv.size()` is read as `ContainerSize(recv)` only when `size` is a
//! recognised length accessor, and a length accessor is `return self.<F>` in a
//! function that *has* a receiver. A `static fn` has none — its first parameter is
//! an ordinary object, so `return o.len` reads that argument's field, not the
//! class's own size. The pair `relational_accessor_instance_covered.axle` and
//! `relational_accessor_static_uncovered.axle` differ only in that: the covered
//! passes `v.size()` (the entry fact `n <= v.size()` is concluded, the bounded
//! read's guard folds), the uncovered passes `MiniVec::lenOf(v)` (a static,
//! so no entry fact and the guard survives).
//!
//! **Rule 2 — a call that may rebind a field through a reference is a field
//! barrier.** A call is a field barrier when it receives the receiver itself, a
//! self alias, or any *reference*-typed bare binding the callee may rebind. A
//! *scalar* binding cannot alias an object and is deliberately not a barrier. The
//! pair `relational_barrier_scalar_covered.axle` and
//! `relational_barrier_reference_uncovered.axle` contrast the two: the scalar
//! call keeps the `probed < self.cap` guard's `cap >= 1` alive, so the masked
//! `self.buf[slot]` elides; the reference call reaches a helper that rebinds a
//! field through it, so it kills the field relations and the invariant's
//! `mask == cap - 1` alone proves nothing — the access keeps its trap. Both
//! samples reach their grow helper through an unconstrained parameter, so
//! `cap >= 1` is never a class invariant either: the guard/barrier — not a
//! re-injected floor — is the only thing that decides.
//!
//! **Rule 3 — a reference-binding call to a proven write-free callee is not a
//! barrier.** The barrier stands in for a missing proof that the callee rebinds a
//! field; the purity summary supplies it. The pair
//! `relational_barrier_pure_call_covered.axle` and
//! `relational_barrier_pure_call_uncovered.axle` pass the same reference binding
//! and differ only in what the callee does: the covered one reads a field
//! (`argmem: read`, `no_free`) so the barrier falls and the masked check elides,
//! the uncovered one writes through the reference so the barrier stands and the
//! check survives. Both reach their grow helper through an unconstrained
//! parameter, so `cap >= 1` is not a class invariant supplying the floor behind
//! the classifier's back.
//!
//! The two halves of each pair fail **through each other**: with the recognition
//! rule lifted, the control elides exactly like the covered sample and the counts
//! collapse to equality — which is why every assertion is a comparison against a
//! twin, never a bare zero. Read on the **raw** module (`emit_ir_raw`), before
//! `run_passes`, so this measures what sema decided and not what LLVM folded.

use axle_codegen::OptLevel;

use super::ir_counts::unproven_reads;
use super::support::{emit_ir_raw, function_body, workspace_root};

const ACCESSOR_INSTANCE: &str =
    "tests/samples/compile_pass/optimize/relational_accessor_instance_covered.axle";
const ACCESSOR_STATIC: &str =
    "tests/samples/compile_pass/optimize/relational_accessor_static_uncovered.axle";
const BARRIER_SCALAR: &str =
    "tests/samples/compile_pass/optimize/relational_barrier_scalar_covered.axle";
const BARRIER_REFERENCE: &str =
    "tests/samples/compile_pass/optimize/relational_barrier_reference_uncovered.axle";
const BARRIER_PURE_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_barrier_pure_call_covered.axle";
const BARRIER_PURE_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_barrier_pure_call_uncovered.axle";

/// The bounded reads of `sum_first` that kept their guard: an undischarged
/// `get(i) ?? d` is opened into the accessor's own guard, a discharged one is a
/// bare load.
fn guarded_reads(ir: &str) -> usize {
    unproven_reads(function_body(ir, "sum_first"))
}

/// The out-of-bounds trap **calls** left in the emitted module — one per
/// surviving bounds check on a raw access. Counting the bare symbol would also
/// count the module's `declare void @axle_panic_oob(...)` line, so a case that
/// elided every trap would still read non-zero and the count would stop
/// distinguishing covered from uncovered.
fn oob_traps(ir: &str) -> usize {
    ir.matches("call void @axle_panic_oob").count()
}

/// The static-accessor control: a `static fn`'s body reads its own first
/// parameter's field, so it is not the class's length accessor and a guard on it
/// does not establish the interprocedural entry fact — the bounded read keeps its
/// guard. Removing the receiver requirement in the length-accessor recognition (the
/// gate that skips a function with no receiver) makes the static read as
/// `v.size()`, the entry fact concludes, and the two guard counts collapse
/// to equality.
#[test]
fn test_accessor_static_is_not_a_length_accessor_so_the_guard_survives() {
    let covered = emit_ir_raw(&workspace_root().join(ACCESSOR_INSTANCE), OptLevel::O1)
        .expect("O1 emit accessor-instance covered");
    let uncovered = emit_ir_raw(&workspace_root().join(ACCESSOR_STATIC), OptLevel::O1)
        .expect("O1 emit accessor-static uncovered");

    assert!(
        guarded_reads(&uncovered) > 0,
        "the control's `get(i) ?? 0` must keep its guard, or this test measures nothing:\n{uncovered}"
    );
    assert!(
        guarded_reads(&covered) < guarded_reads(&uncovered),
        "a real instance accessor must conclude the entry fact and discharge the \
         guard the static-accessor control keeps:\n\
         covered guards = {}, uncovered guards = {}\n\
         covered IR:\n{covered}\nuncovered IR:\n{uncovered}",
        guarded_reads(&covered),
        guarded_reads(&uncovered),
    );
}

/// The reference-binding field barrier: the loop call reaches a helper that
/// rebinds a field through the reference it was handed, so it is a barrier and
/// the masked `self.buf[slot]` keeps its trap. Removing the reference-binding arm
/// of the field-barrier classifier makes the call a non-barrier, the guard's
/// `cap >= 1` survives as in the scalar twin, and the two trap counts collapse to
/// equality.
#[test]
fn test_reference_binding_call_is_a_field_barrier_so_the_masked_check_survives() {
    let scalar = emit_ir_raw(&workspace_root().join(BARRIER_SCALAR), OptLevel::O1)
        .expect("O1 emit barrier-scalar covered");
    let reference = emit_ir_raw(&workspace_root().join(BARRIER_REFERENCE), OptLevel::O1)
        .expect("O1 emit barrier-reference uncovered");

    assert!(
        oob_traps(&reference) > 0,
        "the uncovered case must keep at least one masked-check trap, or this \
         test measures nothing:\n{reference}"
    );
    assert_eq!(
        oob_traps(&scalar),
        0,
        "a scalar argument is not a field barrier, so the masked access must \
         elide:\n{scalar}"
    );
    assert!(
        oob_traps(&reference) > oob_traps(&scalar),
        "a reference-binding call to a rebound-field helper must stay a field \
         barrier and keep the masked check the scalar call elides:\n\
         reference traps = {}, scalar traps = {}\nreference IR:\n{reference}\nscalar IR:\n{scalar}",
        oob_traps(&reference),
        oob_traps(&scalar),
    );
}

/// The purity refinement of the field barrier: a call handed a reference binding
/// is **not** a barrier when the callee is proven to write and free nothing. The
/// covered sample's helper reads a field (`argmem: read`, `no_free`), so the
/// masked `self.buf[slot]` elides; the uncovered sample's helper writes through
/// the reference, so it stays a barrier and the check survives. Dropping the
/// purity read from the classifier makes the covered sample keep its trap — the
/// two counts collapse to equality.
#[test]
fn test_a_reference_call_to_a_proven_no_write_callee_is_not_a_field_barrier() {
    let covered = emit_ir_raw(&workspace_root().join(BARRIER_PURE_COVERED), OptLevel::O1)
        .expect("O1 emit barrier-pure covered");
    let uncovered = emit_ir_raw(&workspace_root().join(BARRIER_PURE_UNCOVERED), OptLevel::O1)
        .expect("O1 emit barrier-pure uncovered");

    assert!(
        oob_traps(&uncovered) > 0,
        "the uncovered case must keep at least one masked-check trap, or this \
         test measures nothing:\n{uncovered}"
    );
    assert_eq!(
        oob_traps(&covered),
        0,
        "a call to a proven write-free helper is not a field barrier, so the \
         masked access must elide:\n{covered}"
    );
    assert!(
        oob_traps(&uncovered) > oob_traps(&covered),
        "a helper that writes through the reference must stay a field barrier and \
         keep the masked check the proven-pure callee elides:\n\
         uncovered traps = {}, covered traps = {}\nuncovered IR:\n{uncovered}\ncovered IR:\n{covered}",
        oob_traps(&uncovered),
        oob_traps(&covered),
    );
}
