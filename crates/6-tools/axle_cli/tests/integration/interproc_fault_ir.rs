//! IR-text guard for the interprocedural conditional-fault elision
//! (`axle_sema::hir_analyses::relational::interproc_fault` +
//! `relational::fault_lower`).
//!
//! A free function reading `h.get(i) ?? 0` under a local guard `i < n` cannot,
//! on its own, prove the read in bounds — `n` is an unconstrained parameter. The
//! interprocedural tier observes that *every* (closed-world) call site passes
//! `v.size()` for `n`, so `n <= h.size()` holds at entry; composed with the
//! local `i < n` this gives `i < h.size()`, discharging the fault. The read then
//! retargets to the raw element, so its nullable box (`{ i1, i64 }`) folds away.
//!
//! The two samples are identical but for the sole call site's `n` argument:
//!
//!   * `relational_interproc_fault_covered.axle` passes `v.size()` — the
//!     entry-fact holds, so the bounded read's box is eliminated.
//!   * `relational_interproc_fault_uncovered.axle` passes the literal `100` —
//!     no entry-fact can be proven, so the identical read keeps its box (and no
//!     raw out-of-bounds read is emitted; `get` still faults to null past the
//!     end).
//!
//! The discriminating signal is the *relative* nullable-box count: the covered
//! sample must carry strictly fewer `{ i1, i64 }` boxes than the uncovered
//! control. Without the interprocedural discharge both keep the box (equal
//! counts) and the assertion fails — the fail-without-fix property. Compared at
//! O1 so LLVM's own optimiser cannot fold the guard behind the pass's back.

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const COVERED: &str = "tests/samples/compile_pass/optimize/relational_interproc_fault_covered.axle";
const UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_interproc_fault_uncovered.axle";
const DF_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_interproc_dataflow_covered.axle";
const DF_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_interproc_dataflow_uncovered.axle";
const DF_CAST_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_interproc_dataflow_cast_covered.axle";
const DF_CAST_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_interproc_dataflow_cast_uncovered.axle";
const FLOOR_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_interproc_size_floor_covered.axle";
const BRIDGE_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_getset_bridge_covered.axle";
const BRIDGE_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_getset_bridge_uncovered.axle";
const QUOTIENT_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_quotient_covered.axle";
const QUOTIENT_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_quotient_uncovered.axle";
const QUOTIENT_SHIFT_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_quotient_shift_covered.axle";
const SELECTION_MIN_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_selection_min_covered.axle";
const SELECTION_MAX_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_selection_max_uncovered.axle";
const INDEX_CAST_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_index_cast_covered.axle";
const INDEX_CAST_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_index_cast_uncovered.axle";
const CAST_WIDENING: &str =
    "tests/samples/compile_pass/optimize/relational_cast_widening_covered.axle";
const CAST_NARROWING: &str =
    "tests/samples/compile_pass/optimize/relational_cast_narrowing_uncovered.axle";
const SET_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_interproc_set_covered.axle";
const SET_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_interproc_set_uncovered.axle";
const TRAIT_ESCAPE: &str =
    "tests/samples/compile_pass/optimize/relational_interproc_fault_trait_escape_uncovered.axle";

/// The nullable-`i64` box (`Option<i64>`-shaped struct) a `get(i) ?? d` idiom
/// materialises — absent once the read retargets to the raw element.
fn nullable_boxes(ir: &str) -> usize {
    ir.matches("{ i1, i64 }").count()
}

/// The out-of-bounds `throw`s a `set(i, v)` guard raises — one per checked set;
/// gone once the write retargets to the raw unchecked store.
fn oob_throws(ir: &str) -> usize {
    ir.matches("IndexOutOfBoundsException").count()
}

/// The post-call exception polls a throwing callee obliges its caller to emit.
///
/// This is the *caller's* half of a discharge, guarded nowhere else: a
/// retarget that removed the call while leaving the poll behind would satisfy
/// every other assertion in this file. The poll is an opaque call plus a
/// thread-local flag read, on whatever path the accessor sat on.
fn exception_polls(ir: &str) -> usize {
    ir.matches("@axle_has_exception").count()
}

#[test]
fn relational_interproc_size_entry_fact_elides_bounded_read_box() {
    let covered = workspace_root().join(COVERED);
    let uncovered = workspace_root().join(UNCOVERED);
    let c = emit_ir(&covered, OptLevel::O1).expect("O1 emit interproc-fault covered");
    let u = emit_ir(&uncovered, OptLevel::O1).expect("O1 emit interproc-fault uncovered");

    // Every call site passing `v.size()` proves `n <= h.size()` at entry, so the
    // covered sample's `h.get(i) ?? 0` retargets to a raw read and drops its box;
    // the literal-`100` control cannot discharge and keeps every box.
    assert!(
        nullable_boxes(&c) < nullable_boxes(&u),
        "the interprocedural size entry-fact must elide the bounded-read box the \
         literal-argument control keeps:\n\
         covered boxes = {}, uncovered boxes = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        nullable_boxes(&c),
        nullable_boxes(&u),
    );
}

#[test]
fn relational_interproc_fault_trait_dispatch_keeps_the_bounded_read_box() {
    // Soundness: `process` is a trait method, so a `dyn Proc` caller
    // (`p.process(v, 100)`) is a call site the closed-world enumeration cannot
    // record. The entry-fact `n <= h.size()` must therefore NOT be discharged,
    // and the `h.get(i) ?? 0` read must keep its nullable box — strictly more
    // than the dispatch-free `relational_interproc_fault_covered.axle` baseline
    // that elides. Without opening the world on `TraitMethod` both elide (equal
    // counts): the fail-without-fix property, and a raw out-of-bounds read at
    // runtime for the trait caller passing `n = 100` on a size-3 list.
    let escape = workspace_root().join(TRAIT_ESCAPE);
    let covered = workspace_root().join(COVERED);
    let e = emit_ir(&escape, OptLevel::O1).expect("O1 emit trait-escape");
    let c = emit_ir(&covered, OptLevel::O1).expect("O1 emit interproc-fault covered");

    assert!(
        nullable_boxes(&e) > nullable_boxes(&c),
        "a trait-dispatched call site must keep the bounded-read box the \
         dispatch-free baseline elides:\n\
         escape boxes = {}, covered boxes = {}\nescape IR:\n{e}\ncovered IR:\n{c}",
        nullable_boxes(&e),
        nullable_boxes(&c),
    );
}

#[test]
fn relational_interproc_dataflow_guard_elides_bounded_read_box() {
    let covered = workspace_root().join(DF_COVERED);
    let uncovered = workspace_root().join(DF_UNCOVERED);
    let c = emit_ir(&covered, OptLevel::O1).expect("O1 emit dataflow-fault covered");
    let u = emit_ir(&uncovered, OptLevel::O1).expect("O1 emit dataflow-fault uncovered");

    // The caller guards `if (n <= v.size())` with a bare local `n` (no syntactic
    // `v.size()` argument), so only the dataflow proof `n <= ContainerSize(v)`
    // at the call node can establish the entry-fact and retarget the read; the
    // unguarded control cannot prove it and keeps every box.
    assert!(
        nullable_boxes(&c) < nullable_boxes(&u),
        "the caller-guard dataflow proof must elide the bounded-read box the \
         unguarded control keeps:\n\
         covered boxes = {}, uncovered boxes = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        nullable_boxes(&c),
        nullable_boxes(&u),
    );
}

#[test]
fn relational_dataflow_proof_bridges_into_the_getset_fault_elision() {
    let covered = workspace_root().join(BRIDGE_COVERED);
    let uncovered = workspace_root().join(BRIDGE_UNCOVERED);
    let c = emit_ir(&covered, OptLevel::O1).expect("O1 emit get/set-bridge covered");
    let u = emit_ir(&uncovered, OptLevel::O1).expect("O1 emit get/set-bridge uncovered");

    // Neither `buf.get(size)` has a syntactic dominating guard. The covered half's
    // loop maintains `size <= buf.size()` (recovered by the pre-meet close-over),
    // so the dataflow proves `size < buf.size()` after the `if set else add` join
    // and stamps the call node — `fault_lower` reads that stamp and folds the box.
    // The control never bounds `size`, so its box stays. Fails without either the
    // pre-meet close-over (the invariant is lost) or the dataflow→fault bridge
    // (the proof never reaches `fault_lower`).
    assert!(
        nullable_boxes(&c) < nullable_boxes(&u),
        "the dataflow proof must fold the get box the unbounded control keeps:\n\
         covered boxes = {}, uncovered boxes = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        nullable_boxes(&c),
        nullable_boxes(&u),
    );
}

#[test]
fn relational_quotient_rule_bounds_the_sift_parent_index() {
    let covered = workspace_root().join(QUOTIENT_COVERED);
    let uncovered = workspace_root().join(QUOTIENT_UNCOVERED);
    let c = emit_ir(&covered, OptLevel::O1).expect("O1 emit quotient covered");
    let u = emit_ir(&uncovered, OptLevel::O1).expect("O1 emit quotient uncovered");

    // `parent = (i - 1) / 2` is `< i` and `>= 0` under the loop guard `i > 0` (the
    // quotient rule `a / k <= a` for a non-negative dividend). Composed with the
    // same guard's `i < h.size()`, it proves `parent < h.size()` and folds the
    // `h.get(parent)` box. The control bounds `i` by a literal `1000` unrelated to
    // `h.size()`, so its box stays. Fails without `close_quotients` (neutering it
    // regresses the covered box `0 -> 4`).
    assert!(
        nullable_boxes(&c) < nullable_boxes(&u),
        "the quotient rule must fold the sift-parent get box the control keeps:\n\
         covered boxes = {}, uncovered boxes = {}",
        nullable_boxes(&c),
        nullable_boxes(&u),
    );
}

#[test]
fn relational_narrowing_index_cast_peels_only_within_the_size_width() {
    let covered = workspace_root().join(INDEX_CAST_COVERED);
    let uncovered = workspace_root().join(INDEX_CAST_UNCOVERED);
    let c = emit_ir(&covered, OptLevel::O1).expect("O1 emit index-cast covered");
    let u = emit_ir(&uncovered, OptLevel::O1).expect("O1 emit index-cast uncovered");

    // `h.get(parent as i32)`: the narrowing cast is value-preserving for an index
    // proven `< h.size()` because the size accessor returns `i32`, so the box
    // folds. The control casts to `i16` — narrower than the `i32` size — so a
    // value `< h.size()` could truncate; the peel is withheld and the box stays.
    assert!(
        nullable_boxes(&c) < nullable_boxes(&u),
        "the width-gated narrowing peel must fold the box the sub-width cast keeps:\n\
         covered boxes = {}, uncovered boxes = {}",
        nullable_boxes(&c),
        nullable_boxes(&u),
    );
}

#[test]
fn relational_size_guard_peels_only_a_value_preserving_cast() {
    let widening = workspace_root().join(CAST_WIDENING);
    let narrowing = workspace_root().join(CAST_NARROWING);
    let w = emit_ir(&widening, OptLevel::O1).expect("O1 emit widening-cast guard");
    let n = emit_ir(&narrowing, OptLevel::O1).expect("O1 emit narrowing-cast guard");

    // The container is a parameter (opaque size), so the guard is the only proof.
    // `size_ctx` peels the widening `v.size() as i64` — the entry-fact holds and
    // the box folds — but must NOT peel the narrowing `v.size() as i8`, which can
    // truncate the size: that box stays. Peeling the narrowing cast would collapse
    // the two (both elide) — and, for a large container, read out of bounds.
    assert!(
        nullable_boxes(&w) < nullable_boxes(&n),
        "only the value-preserving cast may be peeled:\n\
         widening boxes = {}, narrowing boxes = {}\nwidening IR:\n{w}\nnarrowing IR:\n{n}",
        nullable_boxes(&w),
        nullable_boxes(&n),
    );
}

#[test]
fn relational_interproc_size_floor_elides_from_concrete_container_growth() {
    let covered = workspace_root().join(FLOOR_COVERED);
    let uncovered = workspace_root().join(DF_UNCOVERED);
    let c = emit_ir(&covered, OptLevel::O1).expect("O1 emit size-floor covered");
    let u = emit_ir(&uncovered, OptLevel::O1).expect("O1 emit size-floor uncovered");

    // Both calls are unguarded. The covered half passes `n = 2`, provably
    // `<= v.size()` from the three `add`s once the `ContainerSize >= 0` floor
    // anchors a fresh container's size; the uncovered passes `n = 100`, which is
    // not `<= v.size() (>= 3)`, so its box stays. Isolates the floor: without it
    // neither can prove `n <= v.size()` and both keep the box.
    assert!(
        nullable_boxes(&c) < nullable_boxes(&u),
        "the container-size floor must fold the box for a provable `n` the \
         over-large control keeps:\n\
         covered boxes = {}, uncovered boxes = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        nullable_boxes(&c),
        nullable_boxes(&u),
    );
}

#[test]
fn relational_interproc_dataflow_guard_elides_through_a_value_preserving_cast() {
    let covered = workspace_root().join(DF_CAST_COVERED);
    let uncovered = workspace_root().join(DF_CAST_UNCOVERED);
    let c = emit_ir(&covered, OptLevel::O1).expect("O1 emit dataflow-cast covered");
    let u = emit_ir(&uncovered, OptLevel::O1).expect("O1 emit dataflow-cast uncovered");

    // The guard is `if (n <= (v.size() as i64))` — `n` is `i64`, the accessor
    // returns `i32`. The widening cast preserves the size's value, so peeling it
    // in `size_ctx::size_call_place` lets the dataflow prove `n <= ContainerSize(v)`
    // and fold `sum_first`'s box exactly as the un-cast form does; without the
    // peel the guard is unrecognised and the covered half keeps every box like
    // the unguarded control (the `dijkstra_heap` `size < (h.size() as i64)` shape).
    assert!(
        nullable_boxes(&c) < nullable_boxes(&u),
        "the cast guard's dataflow proof must elide the box the unguarded control keeps:\n\
         covered boxes = {}, uncovered boxes = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        nullable_boxes(&c),
        nullable_boxes(&u),
    );
}

#[test]
fn relational_interproc_set_discharge_elides_bounded_write_throw() {
    let covered = workspace_root().join(SET_COVERED);
    let uncovered = workspace_root().join(SET_UNCOVERED);
    let c = emit_ir(&covered, OptLevel::O1).expect("O1 emit set covered");
    let u = emit_ir(&uncovered, OptLevel::O1).expect("O1 emit set uncovered");

    // The write channel (S4): the guarded caller establishes `n <= h.size()`, so
    // `fill`'s `h.set(i < n, v)` retargets to a raw unchecked store — its
    // out-of-range `throw` folds away. The unguarded control keeps the checked
    // set, so it carries strictly more `IndexOutOfBoundsException` throw sites.
    assert!(
        oob_throws(&c) < oob_throws(&u),
        "the discharged set must drop its out-of-bounds throw the checked control keeps:\n\
         covered throws = {}, uncovered throws = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_throws(&c),
        oob_throws(&u),
    );
}

/// Discharging a bounded accessor takes its caller's poll with it.
///
/// `fault_lower` retargets `h.set(i, v)` to a raw store, so the call — and the
/// obligation to ask the runtime whether it threw — is gone with it. The control
/// cannot discharge and keeps both.
///
/// Read at `-O1`, because the poll is emitted by codegen: this is a claim about
/// what sema licensed, not about what LLVM later folded away.
#[test]
fn relational_interproc_discharge_removes_the_caller_exception_poll() {
    let c =
        emit_ir(&workspace_root().join(SET_COVERED), OptLevel::O1).expect("O1 emit set covered");
    let u = emit_ir(&workspace_root().join(SET_UNCOVERED), OptLevel::O1)
        .expect("O1 emit set uncovered");
    assert!(
        exception_polls(&u) > 0,
        "the control must keep a poll, or this test measures nothing:\n{u}"
    );
    assert!(
        exception_polls(&c) < exception_polls(&u),
        "a discharged write leaves no call to poll after: covered = {}, \
         uncovered = {}\ncovered IR:\n{c}",
        exception_polls(&c),
        exception_polls(&u),
    );
}

/// `fill` still declares `! IndexOutOfBoundsException`, but its only `set` was
/// retargeted to a raw store, so `main` does not poll after calling it.
#[test]
fn test_discharged_callee_that_still_declares_throws_is_not_polled_after() {
    let c =
        emit_ir(&workspace_root().join(SET_COVERED), OptLevel::O1).expect("O1 emit set covered");
    let poll_calls = c.matches("call i1 @axle_has_exception").count();
    assert_eq!(
        poll_calls, 0,
        "nothing left in the module can raise, so nothing is polled:
{c}"
    );
}

/// The same rule, reached through the other spelling of a halving.
///
/// `(i - 1) >> 1` and `(i - 1) / 2` compute the same value for a non-negative
/// dividend, which is the premise `close_quotients` already gates on. Firing for
/// one and not the other would make the elision depend on how the source spelt
/// the halving — and the shift is the spelling the hash-probe and midpoint
/// idioms use. Compared against the *same* control as its `/` twin, so a change
/// that broke the rule outright would redden both tests rather than swap which
/// one passes. Fails without the shift arm of `decompose::quotient_operand`
/// (the covered box goes 0 -> 3).
#[test]
fn relational_quotient_rule_reads_a_shift_as_the_same_halving() {
    let covered = workspace_root().join(QUOTIENT_SHIFT_COVERED);
    let uncovered = workspace_root().join(QUOTIENT_UNCOVERED);
    let c = emit_ir(&covered, OptLevel::O1).expect("O1 emit quotient shift covered");
    let u = emit_ir(&uncovered, OptLevel::O1).expect("O1 emit quotient uncovered");
    assert!(
        nullable_boxes(&c) < nullable_boxes(&u),
        "a `>> 1` halving must earn the same bound a `/ 2` one does:\n\
         covered boxes = {}, uncovered boxes = {}",
        nullable_boxes(&c),
        nullable_boxes(&u),
    );
}

/// A minimum is below both its operands at once, and the ordinary join of the
/// two arms keeps neither bound — it can only say `j <= max(a, b)`, which no
/// difference edge names. The control swaps the two arms so the same shape
/// selects the *larger*, which the guard `a < h.size()` does not bound: a
/// recogniser that saw "a ternary over the compared pair" without checking
/// which arm went with which side would fold that one too, and the fold would
/// be an unguarded read past the end. Fails without the rule (covered 0 -> 3).
#[test]
fn relational_selection_rule_bounds_a_minimum_but_not_a_maximum() {
    let covered = workspace_root().join(SELECTION_MIN_COVERED);
    let uncovered = workspace_root().join(SELECTION_MAX_UNCOVERED);
    let c = emit_ir(&covered, OptLevel::O1).expect("O1 emit selection min covered");
    let u = emit_ir(&uncovered, OptLevel::O1).expect("O1 emit selection max uncovered");
    assert!(
        nullable_boxes(&c) < nullable_boxes(&u),
        "a minimum must earn the bound its operand carries, and a maximum must \
         not:\n covered boxes = {}, uncovered boxes = {}",
        nullable_boxes(&c),
        nullable_boxes(&u),
    );
}
