//! IR-text guard for the interprocedural conditional-fault elision
//! (`axle_sema::hir_analyses::relational::fault::interproc_fault` +
//! `relational::fault_lower`).
//!
//! A free function reading `h.get(i) ?? 0` under a local guard `i < n` cannot,
//! on its own, prove the read in bounds — `n` is an unconstrained parameter. The
//! interprocedural tier observes that *every* (closed-world) call site passes
//! `v.size()` for `n`, so `n <= h.size()` holds at entry; composed with the
//! local `i < n` this gives `i < h.size()`, discharging the fault. The read then
//! retargets to the raw element: a bare load with no compare against the
//! container's length.
//!
//! The two samples are identical but for the sole call site's `n` argument:
//!
//!   * `relational_interproc_fault_covered.axle` passes `v.size()` — the
//!     entry-fact holds, so the bounded read's guard is eliminated.
//!   * `relational_interproc_fault_uncovered.axle` passes the literal `100` —
//!     no entry-fact can be proven, so the identical read keeps its guard (and no
//!     raw out-of-bounds read is emitted; `get` still faults to null past the
//!     end).
//!
//! The discriminating signal is the *relative* count of unproven reads
//! ([`unproven_reads_in`]) in the reading function: the `then` block of a read
//! opened into a ternary, or the call to a `get` that keeps its own. The covered
//! sample must carry strictly fewer than the uncovered control. Without the
//! interprocedural discharge both keep the guard (equal counts) and the assertion
//! fails — the fail-without-fix property. Counted in the module as codegen emitted
//! it, so LLVM's own optimiser cannot fold the guard behind the pass's back.
//!
//! A `get(i) ?? d` over repeatable operands is opened into a ternary whether or
//! not a proof reached it (`accessor_coalesce`), so the nullable `{ i1, iN }` box
//! no longer tells a proven read from an unproven one: both are absent.

use axle_codegen::OptLevel;

use super::support::{emit_ir, failure_checks, unproven_reads_in, workspace_root};

/// A sample and the function whose bounded read the pair compares. Scoping to
/// that function keeps the figure free of the ternaries `main` and the linked
/// stdlib carry.
struct Reader {
    sample: &'static str,
    function: &'static str,
}

impl Reader {
    /// Bounded reads this function keeps unproven.
    fn unproven_reads(&self) -> usize {
        unproven_reads_in(self.sample, self.function)
    }
}

const COVERED: Reader = Reader {
    sample: "tests/samples/compile_pass/optimize/relational_interproc_fault_covered.axle",
    function: "sum_first",
};
const UNCOVERED: Reader = Reader {
    sample: "tests/samples/compile_pass/optimize/relational_interproc_fault_uncovered.axle",
    function: "sum_first",
};
const DF_COVERED: Reader = Reader {
    sample: "tests/samples/compile_pass/optimize/relational_interproc_dataflow_covered.axle",
    function: "sum_first",
};
const DF_UNCOVERED: Reader = Reader {
    sample: "tests/samples/compile_pass/optimize/relational_interproc_dataflow_uncovered.axle",
    function: "sum_first",
};
const DF_CAST_COVERED: Reader = Reader {
    sample: "tests/samples/compile_pass/optimize/relational_interproc_dataflow_cast_covered.axle",
    function: "sum_first",
};
const DF_CAST_UNCOVERED: Reader = Reader {
    sample: "tests/samples/compile_pass/optimize/relational_interproc_dataflow_cast_uncovered.axle",
    function: "sum_first",
};
const FLOOR_COVERED: Reader = Reader {
    sample: "tests/samples/compile_pass/optimize/relational_interproc_size_floor_covered.axle",
    function: "sum_first",
};
const BRIDGE_COVERED: Reader = Reader {
    sample: "tests/samples/compile_pass/optimize/relational_getset_bridge_covered.axle",
    function: "probe",
};
const BRIDGE_UNCOVERED: Reader = Reader {
    sample: "tests/samples/compile_pass/optimize/relational_getset_bridge_uncovered.axle",
    function: "probe",
};
const QUOTIENT_COVERED: Reader = Reader {
    sample: "tests/samples/compile_pass/optimize/relational_quotient_covered.axle",
    function: "siftSum",
};
const QUOTIENT_UNCOVERED: Reader = Reader {
    sample: "tests/samples/compile_pass/optimize/relational_quotient_uncovered.axle",
    function: "siftSum",
};
const QUOTIENT_SHIFT_COVERED: Reader = Reader {
    sample: "tests/samples/compile_pass/optimize/relational_quotient_shift_covered.axle",
    function: "siftSum",
};
const SELECTION_MIN_COVERED: Reader = Reader {
    sample: "tests/samples/compile_pass/optimize/relational_selection_min_covered.axle",
    function: "pick",
};
const SELECTION_MAX_UNCOVERED: Reader = Reader {
    sample: "tests/samples/compile_pass/optimize/relational_selection_max_uncovered.axle",
    function: "pick",
};
const INDEX_CAST_COVERED: Reader = Reader {
    sample: "tests/samples/compile_pass/optimize/relational_index_cast_covered.axle",
    function: "siftSum",
};
const INDEX_CAST_UNCOVERED: Reader = Reader {
    sample: "tests/samples/compile_pass/optimize/relational_index_cast_uncovered.axle",
    function: "siftSum",
};
const CAST_WIDENING: Reader = Reader {
    sample: "tests/samples/compile_pass/optimize/relational_cast_widening_covered.axle",
    function: "sum_first",
};
const CAST_NARROWING: Reader = Reader {
    sample: "tests/samples/compile_pass/optimize/relational_cast_narrowing_uncovered.axle",
    function: "sum_first",
};
const SET_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_interproc_set_covered.axle";
const SET_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_interproc_set_uncovered.axle";
const TRAIT_ESCAPE: Reader = Reader {
    sample:
        "tests/samples/compile_pass/optimize/relational_interproc_fault_trait_escape_uncovered.axle",
    function: "process",
};

/// The out-of-bounds `throw`s a `set(i, v)` guard raises — one per checked set;
/// gone once the write retargets to the raw unchecked store.
fn oob_throws(ir: &str) -> usize {
    ir.matches("IndexOutOfBoundsException").count()
}

/// Assert `proved` keeps strictly fewer unproven reads than `unproved`, naming
/// both figures — the shape every elision pair below shares.
fn assert_fewer_unproven_reads(proved: Reader, unproved: Reader, claim: &str) {
    let p = proved.unproven_reads();
    let u = unproved.unproven_reads();
    assert!(
        p < u,
        "{claim}:\nproved sample keeps {p} unproven reads, unproved control keeps {u}"
    );
}

#[test]
fn relational_interproc_size_entry_fact_elides_bounded_read_guard() {
    // Every call site passing `v.size()` proves `n <= h.size()` at entry, so the
    // covered sample's `h.get(i) ?? 0` retargets to a raw read and drops its guard;
    // the literal-`100` control cannot discharge and keeps it.
    assert_fewer_unproven_reads(
        COVERED,
        UNCOVERED,
        "the interprocedural size entry-fact must elide the bounded-read guard the \
         literal-argument control keeps",
    );
}

#[test]
fn relational_interproc_fault_trait_dispatch_keeps_the_bounded_read_guard() {
    // Soundness: `process` is a trait method, so a `dyn Proc` caller
    // (`p.process(v, 100)`) is a call site the closed-world enumeration cannot
    // record. The entry-fact `n <= h.size()` must therefore NOT be discharged,
    // and the `h.get(i) ?? 0` read must keep its guard — strictly more than the
    // dispatch-free `relational_interproc_fault_covered.axle` baseline that
    // elides. Without opening the world on `TraitMethod` both elide (equal
    // counts): the fail-without-fix property, and a raw out-of-bounds read at
    // runtime for the trait caller passing `n = 100` on a size-3 list.
    assert_fewer_unproven_reads(
        COVERED,
        TRAIT_ESCAPE,
        "a trait-dispatched call site must keep the bounded-read guard the \
         dispatch-free baseline elides",
    );
}

#[test]
fn relational_interproc_dataflow_guard_elides_bounded_read_guard() {
    // The caller guards `if (n <= v.size())` with a bare local `n` (no syntactic
    // `v.size()` argument), so only the dataflow proof `n <= ContainerSize(v)`
    // at the call node can establish the entry-fact and retarget the read; the
    // unguarded control cannot prove it and keeps every guard.
    assert_fewer_unproven_reads(
        DF_COVERED,
        DF_UNCOVERED,
        "the caller-guard dataflow proof must elide the bounded-read guard the \
         unguarded control keeps",
    );
}

#[test]
fn relational_dataflow_proof_bridges_into_the_getset_fault_elision() {
    // Neither `buf.get(size)` has a syntactic dominating guard. The covered half's
    // loop maintains `size <= buf.size()` (recovered by the pre-meet close-over),
    // so the dataflow proves `size < buf.size()` after the `if set else add` join
    // and stamps the call node — `fault_lower` reads that stamp and folds the
    // guard. The control never bounds `size`, so its guard stays. Fails without
    // either the pre-meet close-over (the invariant is lost) or the
    // dataflow→fault bridge (the proof never reaches `fault_lower`).
    assert_fewer_unproven_reads(
        BRIDGE_COVERED,
        BRIDGE_UNCOVERED,
        "the dataflow proof must fold the get guard the unbounded control keeps",
    );
}

#[test]
fn relational_quotient_rule_bounds_the_sift_parent_index() {
    // `parent = (i - 1) / 2` is `< i` and `>= 0` under the loop guard `i > 0` (the
    // quotient rule `a / k <= a` for a non-negative dividend). Composed with the
    // same guard's `i < h.size()`, it proves `parent < h.size()` and folds the
    // `h.get(parent)` guard. The control bounds `i` by a literal `1000` unrelated
    // to `h.size()`, so its guard stays. Fails without `close_quotients`.
    assert_fewer_unproven_reads(
        QUOTIENT_COVERED,
        QUOTIENT_UNCOVERED,
        "the quotient rule must fold the sift-parent get guard the control keeps",
    );
}

#[test]
fn relational_narrowing_index_cast_peels_only_within_the_size_width() {
    // `h.get(parent as i32)`: the narrowing cast is value-preserving for an index
    // proven `< h.size()` because the size accessor returns `i32`, so the guard
    // folds. The control casts to `i16` — narrower than the `i32` size — so a
    // value `< h.size()` could truncate; the peel is withheld and the guard stays.
    assert_fewer_unproven_reads(
        INDEX_CAST_COVERED,
        INDEX_CAST_UNCOVERED,
        "the width-gated narrowing peel must fold the guard the sub-width cast keeps",
    );
}

#[test]
fn relational_size_guard_peels_only_a_value_preserving_cast() {
    // The container is a parameter (opaque size), so the guard is the only proof.
    // `size_ctx` peels the widening `v.size() as i64` — the entry-fact holds and
    // the guard folds — but must NOT peel the narrowing `v.size() as i8`, which
    // can truncate the size: that guard stays. Peeling the narrowing cast would
    // collapse the two (both elide) — and, for a large container, read out of
    // bounds.
    assert_fewer_unproven_reads(
        CAST_WIDENING,
        CAST_NARROWING,
        "only the value-preserving cast may be peeled",
    );
}

#[test]
fn relational_interproc_size_floor_elides_from_concrete_container_growth() {
    // Both calls are unguarded. The covered half passes `n = 2`, provably
    // `<= v.size()` from the three `add`s once the `ContainerSize >= 0` floor
    // anchors a fresh container's size; the uncovered passes `n = 100`, which is
    // not `<= v.size() (>= 3)`, so its guard stays. Isolates the floor: without it
    // neither can prove `n <= v.size()` and both keep the guard.
    assert_fewer_unproven_reads(
        FLOOR_COVERED,
        DF_UNCOVERED,
        "the container-size floor must fold the guard for a provable `n` the \
         over-large control keeps",
    );
}

#[test]
fn relational_interproc_dataflow_guard_elides_through_a_value_preserving_cast() {
    // The guard is `if (n <= (v.size() as i64))` — `n` is `i64`, the accessor
    // returns `i32`. The widening cast preserves the size's value, so peeling it
    // in `size_ctx::size_call_place` lets the dataflow prove `n <= ContainerSize(v)`
    // and fold `sum_first`'s guard exactly as the un-cast form does; without the
    // peel the guard is unrecognised and the covered half keeps every guard like
    // the unguarded control (the `dijkstra_heap` `size < (h.size() as i64)` shape).
    assert_fewer_unproven_reads(
        DF_CAST_COVERED,
        DF_CAST_UNCOVERED,
        "the cast guard's dataflow proof must elide the guard the unguarded control keeps",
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
         covered throws = {}, uncovered throws = {}\ncovered IR:\n{c}",
        oob_throws(&c),
        oob_throws(&u),
    );
}

/// Discharging a bounded accessor takes its caller's failure check with it.
///
/// `fault_lower` retargets `h.set(i, v)` to a raw store, so the call — and the
/// obligation to ask whether it failed — is gone with it. The control cannot
/// discharge and keeps both.
///
/// Read at `-O1`, because the check is emitted by codegen: this is a claim about
/// what sema licensed, not about what LLVM later folded away.
#[test]
fn relational_interproc_discharge_removes_the_caller_exception_check() {
    let c =
        emit_ir(&workspace_root().join(SET_COVERED), OptLevel::O1).expect("O1 emit set covered");
    let u = emit_ir(&workspace_root().join(SET_UNCOVERED), OptLevel::O1)
        .expect("O1 emit set uncovered");
    assert!(
        failure_checks(&u) > 0,
        "the control must keep a check, or this test measures nothing:\n{u}"
    );
    assert!(
        failure_checks(&c) < failure_checks(&u),
        "a discharged write leaves no call to ask after: covered = {}, \
         uncovered = {}\ncovered IR:\n{c}",
        failure_checks(&c),
        failure_checks(&u),
    );
}

/// `fill` still declares `! IndexOutOfBoundsException`, but its only `set` was
/// retargeted to a raw store, so nothing is left in the module that could
/// raise — and nothing asks.
#[test]
fn test_discharged_callee_that_still_declares_throws_is_not_asked_after() {
    let c =
        emit_ir(&workspace_root().join(SET_COVERED), OptLevel::O1).expect("O1 emit set covered");
    assert_eq!(
        failure_checks(&c),
        0,
        "nothing left in the module can raise, so nothing asks:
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
/// one passes. Fails without the shift arm of `decompose::quotient_operand`.
#[test]
fn relational_quotient_rule_reads_a_shift_as_the_same_halving() {
    assert_fewer_unproven_reads(
        QUOTIENT_SHIFT_COVERED,
        QUOTIENT_UNCOVERED,
        "a `>> 1` halving must earn the same bound a `/ 2` one does",
    );
}

/// A minimum is below both its operands at once, and the ordinary join of the
/// two arms keeps neither bound — it can only say `j <= max(a, b)`, which no
/// difference edge names. The control swaps the two arms so the same shape
/// selects the *larger*, which the guard `a < h.size()` does not bound: a
/// recogniser that saw "a ternary over the compared pair" without checking
/// which arm went with which side would fold that one too, and the fold would
/// be an unguarded read past the end. Fails without the rule.
#[test]
fn relational_selection_rule_bounds_a_minimum_but_not_a_maximum() {
    assert_fewer_unproven_reads(
        SELECTION_MIN_COVERED,
        SELECTION_MAX_UNCOVERED,
        "a minimum must earn the bound its operand carries, and a maximum must not",
    );
}
