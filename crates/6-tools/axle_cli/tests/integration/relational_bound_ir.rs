//! IR-text guard for the relational difference-bound bounds-check elision
//! (`axle_sema_passes::hir_analyses::relational`).
//!
//! The pass stamps `BoundsCheckPolicy::Elided` on an `arr[i]` whose index a
//! chain of difference relations proves within `[0, len)` — here the two-hop
//! `i < n` (a guard) and `n <= a.length` (a second guard) composing to
//! `i < a.length` on a runtime-length `i32[]`, which the per-value `range` pass
//! (variable-vs-constant only) and the single-hop lowering narrowing both miss.
//!
//! The two samples are identical but for the linking guard:
//!
//!   * `relational_transitive_covered.axle` guards `i >= 0 && i < n && n <= a.length`
//!     — the chain closes, so the `a[i]` trap folds away.
//!   * `relational_transitive_uncovered.axle` drops the `n <= a.length` link, so
//!     the chain cannot close and the trap survives.
//!
//! The discriminating signal is the *relative* trap count: the covered sample
//! must carry strictly fewer `axle_panic_oob` traps than the uncovered control.
//! Without the pass both keep the trap (equal counts), so the assertion fails —
//! the fail-without-fix property. Compared at O1 so LLVM's own optimiser cannot
//! fold the guard behind the pass's back.
//! Read on the **raw** (pre-pipeline) module. What this asserts is what *our*
//! passes proved, and the `-O1` pipeline runs `early-cse`, which proves some
//! of it by itself on samples this small — it elides the control's guards too,
//! and the comparison stops separating the two. The raw module is the one place
//! only sema has acted.

use axle_common::abi::symbol;

use axle_codegen::OptLevel;

use super::support::{emit_ir, emit_ir_raw, function_body, workspace_root};

const COVERED: &str = "tests/samples/compile_pass/optimize/relational_transitive_covered.axle";
const UNCOVERED: &str = "tests/samples/compile_pass/optimize/relational_transitive_uncovered.axle";
const STENCIL: &str = "tests/samples/compile_pass/optimize/relational_stencil.axle";
const STENCIL_OFF: &str =
    "tests/samples/compile_pass/optimize/relational_stencil_offbyone_uncovered.axle";
const DOWN_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_downneighbour_covered.axle";
const DOWN_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_downneighbour_uncovered.axle";
const MOD_COVERED: &str = "tests/samples/compile_pass/optimize/relational_modulo_covered.axle";
const MOD_UNCOVERED: &str = "tests/samples/compile_pass/optimize/relational_modulo_uncovered.axle";
const MASK_COVERED: &str = "tests/samples/compile_pass/optimize/relational_maskfield_covered.axle";
const MASK_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_maskfield_uncovered.axle";
const MASK_ADDR_ESCAPE: &str =
    "tests/samples/compile_pass/optimize/relational_maskfield_addr_escape.axle";
const WRITE_COVERED: &str = "tests/samples/compile_pass/optimize/relational_writepath_covered.axle";
const WRITE_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_writepath_uncovered.axle";
const FIELDLEN_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_fieldlen_covered.axle";
const FIELDLEN_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_fieldlen_uncovered.axle";
const CTOR_CAP_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_ctor_capacity_covered.axle";
const CTOR_CAP_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_ctor_capacity_uncovered.axle";
const SHIFT_CANCEL_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_shift_cancel_covered.axle";
const SHIFT_CANCEL_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_shift_cancel_uncovered.axle";
const LET_WIDTH_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_let_width_covered.axle";
const LET_WIDTH_REASSIGNED: &str =
    "tests/samples/compile_pass/optimize/relational_let_width_reassigned.axle";
const BREAK_COVERED: &str = "tests/samples/compile_pass/optimize/relational_break_covered.axle";
const BREAK_UNCOVERED: &str = "tests/samples/compile_pass/optimize/relational_break_uncovered.axle";
const PLACEFIELD_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_placefield_covered.axle";
const PLACEFIELD_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_placefield_uncovered.axle";
const PLACEFIELD_LOCAL_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_placefield_local_covered.axle";
const PLACEFIELD_LOCAL_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_placefield_local_uncovered.axle";
const POSITIVITY_VIS_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_positivity_public_setter_covered.axle";
const POSITIVITY_VIS_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_positivity_public_setter_uncovered.axle";
const SIFT_REBIND_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_sift_rebind_covered.axle";
const SIFT_REBIND_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_sift_rebind_uncovered.axle";
const GROW_PRECOND_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_grow_precondition_covered.axle";
const GROW_PRECOND_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_grow_precondition_uncovered.axle";
const FOROF_COVERED: &str = "tests/samples/compile_pass/optimize/relational_forof_covered.axle";
const FOROF_UNCOVERED: &str = "tests/samples/compile_pass/optimize/relational_forof_uncovered.axle";
const FORLOOP_COVERED: &str = "tests/samples/compile_pass/optimize/relational_forloop_covered.axle";
const FORLOOP_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_forloop_uncovered.axle";
const DOWHILE_COVERED: &str = "tests/samples/compile_pass/optimize/relational_dowhile_covered.axle";
const DOWHILE_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_dowhile_uncovered.axle";

const MIN_BOUND_COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_min_bound_covered.axle";
const MIN_BOUND_UNCOVERED: &str =
    "tests/samples/compile_pass/optimize/relational_min_bound_uncovered.axle";
const MIN_BOUND_REASSIGNED: &str =
    "tests/samples/compile_pass/optimize/relational_min_bound_reassigned_uncovered.axle";

fn oob_mentions(ir: &str) -> usize {
    ir.matches(&format!("@{}", symbol::PANIC_OOB)).count()
}

#[test]
fn relational_transitive_chain_elides_covered_guard() {
    let covered = workspace_root().join(COVERED);
    let uncovered = workspace_root().join(UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit covered");
    let u = emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit uncovered");

    // Both would guard `a[i]` without the pass; the closed `i < n <= a.length`
    // chain removes the covered sample's trap, so it has strictly fewer
    // mentions than the control that lacks the `n <= a.length` link.
    assert!(
        oob_mentions(&c) < oob_mentions(&u),
        "the transitive chain must elide the guard the control keeps:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_mentions(&c),
        oob_mentions(&u),
    );
}

#[test]
fn relational_affine_offset_elides_neighbour_only_under_strict_bound() {
    // `a[i] + a[i+1]` under `i < n && n < a.length` (strict) proves BOTH the
    // base and the +1 neighbour in bounds; the non-strict `n <= a.length`
    // control leaves `a[i+1]` reachable at `a.length`, so its guard survives.
    // The offset-aware sample therefore has strictly fewer traps — proof the
    // pass honours the constant offset instead of eliding the neighbour blindly
    // (which would be an out-of-bounds read).
    let strict = workspace_root().join(STENCIL);
    let nonstrict = workspace_root().join(STENCIL_OFF);
    let s = emit_ir_raw(&strict, OptLevel::O1).expect("O1 emit stencil");
    let n = emit_ir_raw(&nonstrict, OptLevel::O1).expect("O1 emit stencil off-by-one");

    assert!(
        oob_mentions(&s) < oob_mentions(&n),
        "the strict bound must elide the +1 neighbour the non-strict control keeps:\n\
         strict mentions = {}, non-strict mentions = {}\nstrict IR:\n{s}\nnon-strict IR:\n{n}",
        oob_mentions(&s),
        oob_mentions(&n),
    );
}

#[test]
fn relational_literal_lower_bound_elides_down_neighbour_only_under_ge_one() {
    // `a[i-1]` needs `i - 1 >= 0`, i.e. `i >= 1`. The covered sample guards
    // `i >= 1` (a literal lower bound against κ0) and elides; the `i >= 0`
    // control leaves `a[i-1]` possibly `a[-1]`, so its guard survives. Strictly
    // fewer traps in the covered sample proves the literal bound is honoured
    // without eliding a below-zero access.
    let covered = workspace_root().join(DOWN_COVERED);
    let uncovered = workspace_root().join(DOWN_UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit down covered");
    let u = emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit down uncovered");

    assert!(
        oob_mentions(&c) < oob_mentions(&u),
        "`i >= 1` must elide the down-neighbour the `i >= 0` control keeps:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_mentions(&c),
        oob_mentions(&u),
    );
}

#[test]
fn relational_modulo_by_length_elides_only_a_non_negative_dividend() {
    // `a[s]` with `s = hh % a.length` elides when `hh >= 0` (a masked dividend,
    // so `s in [0, len)`); the unmasked control leaves `s`'s sign unknown (`%`
    // takes the dividend's sign) and keeps the check. Strictly fewer traps in
    // the covered sample proves the modulo upper bound rides a proven-non-
    // negative lower bound — never eliding a possibly-negative slot.
    let covered = workspace_root().join(MOD_COVERED);
    let uncovered = workspace_root().join(MOD_UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit modulo covered");
    let u = emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit modulo uncovered");

    assert!(
        oob_mentions(&c) < oob_mentions(&u),
        "a non-negative dividend must elide the slot the unmasked control keeps:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_mentions(&c),
        oob_mentions(&u),
    );
}

#[test]
fn relational_class_invariant_elides_masked_field_index_only_under_a_capacity_guard() {
    // Stage-2 consumption: a verified class invariant (`buf.length == cap`,
    // `mask == cap - 1`) elides `self.buf[pos & self.mask]` when `cap >= 1` —
    // hence `mask >= 0`, so the masked slot lies in `[0, buf.length)`. The
    // covered sample establishes the floor (`self.cap = 16` at construction and
    // a literal grow argument that discharges through its widening cast). The
    // control reaches its grow helper through an unconstrained parameter, so the
    // floor never discharges and the constant-bounded probe supplies none — the
    // identical access keeps its trap. Strictly fewer traps in the covered
    // sample proves the masked bound rides a proven-non-negative mask, never
    // eliding a `mask < 0` slot.
    let covered = workspace_root().join(MASK_COVERED);
    let uncovered = workspace_root().join(MASK_UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit maskfield covered");
    let u = emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit maskfield uncovered");

    assert!(
        oob_mentions(&c) < oob_mentions(&u),
        "the capacity-guarded masked index must elide the access the constant-bounded control keeps:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_mentions(&c),
        oob_mentions(&u),
    );
}

#[test]
fn relational_addr_escaped_invariant_field_keeps_the_masked_check() {
    // Soundness: a class whose method takes `&self.mask` and stores through it
    // (`*p = -1`) can bear no `mask == cap - 1` invariant — the escape is an
    // opaque mutation channel the verifier's assume-guarantee barrier would
    // re-inject the candidate across. The addr-escape sample is otherwise
    // identical to `relational_maskfield_covered.axle`, so its masked
    // `self.buf[x & self.mask]` must KEEP its trap (strictly more mentions than
    // the escape-free covered baseline that elides). Without the
    // `address_escaped_fields` drop both elide (equal counts) — the
    // fail-without-fix property, and a silent out-of-bounds read at runtime.
    let escaped = workspace_root().join(MASK_ADDR_ESCAPE);
    let covered = workspace_root().join(MASK_COVERED);
    let e = emit_ir_raw(&escaped, OptLevel::O1).expect("O1 emit maskfield addr-escape");
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit maskfield covered");

    assert!(
        oob_mentions(&e) > oob_mentions(&c),
        "an address-escaped invariant field must keep the check the escape-free baseline elides:\n\
         escaped mentions = {}, covered mentions = {}\nescaped IR:\n{e}\ncovered IR:\n{c}",
        oob_mentions(&e),
        oob_mentions(&c),
    );
}

#[test]
fn relational_interprocedural_cap_positivity_elides_write_path_masked_index() {
    // The write-path tier: a masked index in an unbounded `while (true)` probe
    // (no local capacity guard) elides only because `cap >= 1` is a verified
    // class invariant — the private `__regrow` is called solely with `cap * 2`,
    // so its `newCap >= 1` precondition discharges at every (rung-enumerable)
    // call site. The control reaches `__regrow` through an unconstrained
    // argument, so `cap >= 1` is undischargeable and the access keeps its check.
    // Strictly fewer traps in the covered sample proves the interprocedural
    // discharge fires only when *every* call site is `>= 1`.
    let covered = workspace_root().join(WRITE_COVERED);
    let uncovered = workspace_root().join(WRITE_UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit writepath covered");
    let u = emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit writepath uncovered");

    assert!(
        oob_mentions(&c) < oob_mentions(&u),
        "interprocedural `cap >= 1` must elide the write-path masked index the unconstrained-grow control keeps:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_mentions(&c),
        oob_mentions(&u),
    );
}

#[test]
fn relational_class_invariant_elides_field_backed_array_index() {
    // The `size <= cap` consumption last-mile: a direct `self.data[i]` (a
    // field-backed array) elides when the guard `i < self.len` composes through
    // the two verified class invariants `len <= cap` and `cap == data.length`
    // to `i < data.length`. The covered sample carries the `i < self.len` upper
    // guard that closes the chain; the control drops it, so nothing bounds `i`
    // above `data.length` and the identical access keeps its trap. Strictly
    // fewer traps in the covered sample proves the field-length chain is
    // consumed, not just verified.
    let covered = workspace_root().join(FIELDLEN_COVERED);
    let uncovered = workspace_root().join(FIELDLEN_UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit fieldlen covered");
    let u = emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit fieldlen uncovered");

    assert!(
        oob_mentions(&c) < oob_mentions(&u),
        "the field-length invariant chain must elide `self.data[i]` the no-upper-guard control keeps:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_mentions(&c),
        oob_mentions(&u),
    );
}

#[test]
fn relational_ctor_capacity_positivity_carries_through_a_constructor_parameter() {
    // A container built as `new Map(c)` rather than with a literal capacity.
    // `cap >= 1` is what a literal `self.cap = 8` gives for free and a parameter
    // does not, and it is the half of `len <= cap == keys.length` the whole
    // class rests on — so the covered sample clamps the parameter and the
    // control does not.
    //
    // The control's surviving traps are **correct, not missed**: without the
    // clamp the class really is out of bounds at `new Map(0)` (`put` sees
    // `len >= cap`, grows to `0 * 2`, and stores into a zero-length buffer).
    // So this pair pins the *boundary* — the invariant is carried through a
    // constructor parameter when the class states it, and refused when it does
    // not — rather than measuring a missing tier. Both samples run and return
    // 55, so the covered side's elisions are checked by exit code too.
    let covered = workspace_root().join(CTOR_CAP_COVERED);
    let uncovered = workspace_root().join(CTOR_CAP_UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit ctor-capacity covered");
    let u = emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit ctor-capacity uncovered");

    assert!(
        oob_mentions(&c) < oob_mentions(&u),
        "a class that establishes `cap >= 1` must carry the invariant through its \
         constructor parameter, where the unclamped control cannot:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_mentions(&c),
        oob_mentions(&u),
    );
}

#[test]
fn relational_shift_cancellation_bounds_an_index_carrying_a_variable_shift() {
    // The SwissTable meta mirror: `meta[slot + cap]` against a buffer allocated
    // `cap + 16`. `slot + cap < meta.length` is a three-variable constraint the
    // difference-bound domain cannot store, and is answered anyway by splitting
    // the sum through κ0 so `cap` cancels — leaving `slot < 16`, the guard
    // already wrapping the write.
    //
    // The control shifts by a second field holding the same value at runtime but
    // given its own opaque source, so nothing relates it to the buffer's length:
    // nothing cancels and the check is correctly kept. Renaming the term is not
    // enough for a control — a `stride` that *is* tied to `cap` cancels too, and
    // rightly, because the relation genuinely holds. Both samples return 77, so
    // the covered side's elisions answer to an exit code as well as a count.
    let covered = workspace_root().join(SHIFT_CANCEL_COVERED);
    let uncovered = workspace_root().join(SHIFT_CANCEL_UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit shift-cancel covered");
    let u = emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit shift-cancel uncovered");

    assert!(
        oob_mentions(&c) < oob_mentions(&u),
        "cancelling a shift the length also carries must bound the mirror write \
         the unrelated-shift control keeps:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_mentions(&c),
        oob_mentions(&u),
    );
}

#[test]
fn relational_an_immutable_let_bounds_exactly_like_the_const_beside_it() {
    // `const_fold` propagates a local into its uses, and the difference-bound
    // engine needs that literal: `new i8[c + W]` seeds `meta.length == cap +
    // W` only when one side is constant. Propagating only a *declared* `const`
    // made two spellings that mean the same thing compile to different facts,
    // and the `let` side lost every bound in the class.
    //
    // Covered vs `relational_shift_cancel_covered` — byte-identical but for the
    // keyword — must therefore agree exactly. The reassigned control is the
    // soundness half: a width the body writes may not be substituted, even
    // though the write is on a branch that never runs, because a literal
    // standing for a value the program may not hold becomes a wrong length
    // relation and then an elided guard on a genuine overrun. All three return
    // 77, so the elisions answer to an exit code as well as a count.
    let with_let = emit_ir(&workspace_root().join(LET_WIDTH_COVERED), OptLevel::O1)
        .expect("O1 emit let-width covered");
    let with_const = emit_ir(&workspace_root().join(SHIFT_CANCEL_COVERED), OptLevel::O1)
        .expect("O1 emit const-width covered");
    let reassigned = emit_ir(&workspace_root().join(LET_WIDTH_REASSIGNED), OptLevel::O1)
        .expect("O1 emit let-width reassigned");

    assert_eq!(
        oob_mentions(&with_let),
        oob_mentions(&with_const),
        "an immutable `let` must bound exactly like the `const` it is spelled \
         against:\nlet IR:\n{with_let}\nconst IR:\n{with_const}",
    );
    assert!(
        oob_mentions(&with_let) < oob_mentions(&reassigned),
        "a width the body writes must not be propagated:\n\
         unwritten mentions = {}, reassigned mentions = {}\nreassigned IR:\n{reassigned}",
        oob_mentions(&with_let),
        oob_mentions(&reassigned),
    );
}

#[test]
fn relational_break_modelled_loop_elides_under_the_fallthrough_guard() {
    // The CFG models `break`: a `while (true) { if (i >= n) break; a[i]; }`
    // loop is analysed instead of bailed, and the break-guard's fall-through
    // (`i < n`) composes with a dominating `n <= a.length` to elide `a[i]`. The
    // control drops the `n <= a.length` link, so `i < a.length` is unprovable and
    // the identical access keeps its trap — proof the loop is analysed *and* the
    // elision still rides a real length bound, not the loop shape alone. Without
    // break modelling both bail and keep the trap (equal counts) — fail-without.
    let covered = workspace_root().join(BREAK_COVERED);
    let uncovered = workspace_root().join(BREAK_UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit break covered");
    let u = emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit break uncovered");

    assert!(
        oob_mentions(&c) < oob_mentions(&u),
        "the break-modelled loop must elide under `n <= a.length` the control keeps:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_mentions(&c),
        oob_mentions(&u),
    );
}

#[test]
fn relational_place_rooted_field_elides_arr_access_from_the_class_invariant() {
    // Universality: `arr.data[i]` for a *parameter* `arr` elides from the class
    // invariant instantiated onto that place (`arr.count <= arr.data.length`) —
    // "elide any field from any field", not only self-rooted. The covered sample
    // guards `add` so `count <= cap == data.length` is a verified invariant; the
    // control drops the guard so the invariant is unprovable and the identical
    // `arr.data[i]` keeps its check. Fewer traps in the covered sample proves the
    // place-rooted access rides a real verified invariant, not the loop shape.
    let covered = workspace_root().join(PLACEFIELD_COVERED);
    let uncovered = workspace_root().join(PLACEFIELD_UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit placefield covered");
    let u = emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit placefield uncovered");

    assert!(
        oob_mentions(&c) < oob_mentions(&u),
        "the place-rooted field access must elide from the instantiated invariant the control keeps:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_mentions(&c),
        oob_mentions(&u),
    );
}

#[test]
fn relational_place_rooted_field_elides_a_constructed_local() {
    // Locals: a `let v = new Ring()` gets its class invariant seeded at the
    // construction node, so `v.data[i]` elides from `v.count <= v.data.length`.
    // The control drops `add`'s guard so the invariant is unverifiable and the
    // identical access keeps its check.
    let covered = workspace_root().join(PLACEFIELD_LOCAL_COVERED);
    let uncovered = workspace_root().join(PLACEFIELD_LOCAL_UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit placefield-local covered");
    let u = emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit placefield-local uncovered");

    assert!(
        oob_mentions(&c) < oob_mentions(&u),
        "the constructed local's access must elide from its seeded invariant the control keeps:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_mentions(&c),
        oob_mentions(&u),
    );
}

#[test]
fn relational_positivity_discharges_only_for_a_private_setter() {
    // The positivity `cap >= 1` discharge enumerates a setter's call sites, and
    // what makes that trustworthy is a property of the call graph — no
    // override, no trait slot, no function value — not the `__` spelling. The
    // uncovered twin adds a `resize(0)` in a method `main` never calls, leaving
    // `mask == -1`, so `self.buf[slot]` must keep its check. Fails without the
    // enumeration oracle and without the per-argument discharge.
    let covered = workspace_root().join(POSITIVITY_VIS_COVERED);
    let uncovered = workspace_root().join(POSITIVITY_VIS_UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit positivity private-setter covered");
    let u =
        emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit positivity public-setter uncovered");

    assert!(
        oob_mentions(&c) < oob_mentions(&u),
        "the private setter's discharge must elide the masked read the public setter keeps:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_mentions(&c),
        oob_mentions(&u),
    );
}

#[test]
fn relational_sift_counter_rebind_elides_under_the_recovered_length_bound() {
    // The CFG-granularity wall: a sift loop advances its counter by the rebind
    // `i = parent` (parent = (i - 1) / 2), not a linear `i = i - 1`. Each statement
    // is its own CFG node, so the rebind's `forget(i)` severs the transitive
    // `parent -> i -> a.length` chain that the sparse per-edge merge cannot then
    // recover — the access keeps its check. The kernel `eliminate_key` projection
    // (composing `parent <= a.length` as a direct edge before the kill) plus the
    // loop-header merge closure generalised over every length term recover it, so
    // the covered sample's `a[parent]` folds. The control drops the outer
    // `size < a.length` guard, so nothing bounds the counter and the identical
    // access keeps its trap. Without the projection both keep the trap (equal
    // counts) — the fail-without-fix property. Compared at O1 so LLVM cannot fold
    // the guard behind the pass's back.
    let covered = workspace_root().join(SIFT_REBIND_COVERED);
    let uncovered = workspace_root().join(SIFT_REBIND_UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit sift rebind covered");
    let u = emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit sift rebind uncovered");

    assert!(
        oob_mentions(&c) < oob_mentions(&u),
        "the rebind counter's access must elide under the recovered length bound the control keeps:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_mentions(&c),
        oob_mentions(&u),
    );
}

#[test]
fn relational_grow_precondition_discharges_only_for_a_private_helper() {
    // The grow-helper precondition discharge (`grow_precondition`) enumerates the
    // helper's call sites to prove each establishes `len <= newCap`, so the class
    // invariant `len <= cap` survives the capacity rebind and elides the guarded
    // read `self.data[i]` (`i < self.len`). That enumeration is complete only for a
    // `__`-private helper (its rung confines its callers to the class); a **public**
    // helper is reachable from outside with an arbitrary `newCap` (`v.growTo(0)`
    // shrinking the buffer under the live length), so the precondition is
    // unverifiable and the read must keep its check. The two samples differ only in
    // the helper's visibility — `__growTo` (private) vs `growTo` (public) — so this
    // isolates the fail-closed `is_private()` gate that mirrors positivity's. Fails
    // without the gate (the public helper would elide the read — a silent
    // out-of-bounds load). O1 so LLVM cannot fold behind the pass.
    let covered = workspace_root().join(GROW_PRECOND_COVERED);
    let uncovered = workspace_root().join(GROW_PRECOND_UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit grow-precondition private");
    let u = emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit grow-precondition public");

    assert!(
        oob_mentions(&c) < oob_mentions(&u),
        "the private grow helper's discharge must elide the guarded read the public helper keeps:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_mentions(&c),
        oob_mentions(&u),
    );
}

/// The append store `self.data[self.len] = v` needs both halves of its index.
/// The upper one is the class invariant `len <= cap == data.length` after the
/// grow. The lower one is `len >= 0`, which `self.len = self.len + 1` keeps only
/// if the step cannot wrap: `len < cap <= data.length`, and an array length fits
/// its `i64` header, so `len + 1` cannot pass the type's maximum. Without that
/// ceiling the engine drops the floor at the increment, the invariant `len >= 0`
/// is never re-proven, and the store keeps its trap. The public-helper control
/// loses the upper half, so its `add` keeps the trap whatever the floor does.
#[test]
fn relational_append_store_elides_once_the_length_fits_its_header() {
    let covered = workspace_root().join(GROW_PRECOND_COVERED);
    let uncovered = workspace_root().join(GROW_PRECOND_UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit grow-precondition private");
    let u = emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit grow-precondition public");
    let covered_add = function_body(&c, "Vec.add");
    let uncovered_add = function_body(&u, "Vec.add");

    assert!(
        oob_mentions(uncovered_add) > 0,
        "the control's `add` must keep its trap, or this test proves nothing:\n{uncovered_add}"
    );
    assert_eq!(
        oob_mentions(covered_add),
        0,
        "the append store must be proven in range on both sides:\n{covered_add}"
    );
}

/// A `min` / `max` clamp bounds an index by its operands. `(x + k).min(w -
/// 1).max(0)` is at most `w - 1` and at least `0` whatever `x + k` is, so under
/// `w <= px.length` the read `px[a]` is in range and its trap folds. The control
/// drops the guard, so nothing relates `w` to the length and the trap stays;
/// the reassigned twin rewrites `w`'s stand-in between the clamp and the read,
/// so the relation describes a value it no longer holds and the trap must stay
/// as well. Without the extremum seeds all three keep the trap (equal counts).
#[test]
fn relational_min_max_clamp_elides_only_under_the_dominating_length_bound() {
    let covered = emit_ir_raw(&workspace_root().join(MIN_BOUND_COVERED), OptLevel::O1)
        .expect("O1 emit min-bound covered");
    let uncovered = emit_ir_raw(&workspace_root().join(MIN_BOUND_UNCOVERED), OptLevel::O1)
        .expect("O1 emit min-bound uncovered");
    let reassigned = emit_ir_raw(&workspace_root().join(MIN_BOUND_REASSIGNED), OptLevel::O1)
        .expect("O1 emit min-bound reassigned");

    assert!(
        oob_mentions(&uncovered) > 0,
        "the control must carry the trap this measures against, or the \
         comparison proves nothing:\n{uncovered}"
    );
    assert!(
        oob_mentions(&covered) < oob_mentions(&uncovered),
        "the clamp must elide `px[a]` under `w <= px.length` the control keeps:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{covered}\n\
         uncovered IR:\n{uncovered}",
        oob_mentions(&covered),
        oob_mentions(&uncovered),
    );
    assert!(
        oob_mentions(&covered) < oob_mentions(&reassigned),
        "a bound rewritten after the clamp must keep the check:\n\
         covered mentions = {}, reassigned mentions = {}\nreassigned IR:\n{reassigned}",
        oob_mentions(&covered),
        oob_mentions(&reassigned),
    );
}

/// The for-of loop is modelled, not bailed. `for i of 0..n` binds `i` to
/// `[0, n)` on the header's guard-true; the dominating `n <= a.length` composes
/// with it to `i < a.length`, so `a[i]` elides. The control drops the
/// `n <= a.length` link, so the range's `i < n` bounds nothing against
/// `a.length` and the identical access keeps its trap. Without the modelled
/// loop both bail and keep the trap (equal counts) — the fail-without-fix
/// property. The control's non-zero count keeps the comparison from passing on
/// an empty module.
#[test]
fn relational_forof_range_loop_elides_under_the_dominating_length_bound() {
    let covered = workspace_root().join(FOROF_COVERED);
    let uncovered = workspace_root().join(FOROF_UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit for-of covered");
    let u = emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit for-of uncovered");

    assert!(
        oob_mentions(&u) > 0,
        "the control must carry the trap this measures against, or the \
         comparison proves nothing:\n{u}"
    );
    assert!(
        oob_mentions(&c) < oob_mentions(&u),
        "the modelled for-of range must elide `a[i]` under `n <= a.length` the \
         control keeps:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_mentions(&c),
        oob_mentions(&u),
    );
}

/// The C-style `for` is modelled, not bailed, and its update runs on the latch:
/// the header's `i < n` composed with the dominating `n <= a.length` proves
/// `i < a.length`, so `a[i]` elides. The control drops the `n <= a.length`
/// link, so the header bounds nothing against `a.length` and the identical
/// access keeps its trap. Without the modelled loop both bail (equal counts).
#[test]
fn relational_c_style_for_loop_elides_under_the_dominating_length_bound() {
    let covered = workspace_root().join(FORLOOP_COVERED);
    let uncovered = workspace_root().join(FORLOOP_UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit for-loop covered");
    let u = emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit for-loop uncovered");

    assert!(
        oob_mentions(&u) > 0,
        "the control must carry the trap this measures against, or the \
         comparison proves nothing:\n{u}"
    );
    assert!(
        oob_mentions(&c) < oob_mentions(&u),
        "the modelled C-style for must elide `a[i]` under `n <= a.length` the \
         control keeps:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_mentions(&c),
        oob_mentions(&u),
    );
}

/// The `do { body } while (cond)` loop is modelled as a post-test: the body is
/// entered from a `pre` node on the first iteration and only re-entered through
/// the header on the latch, so the guard-true is never read on the iteration
/// that did not test the condition. The dominating `i < n && n <= a.length`
/// spells the loop's own `i < n`, so the two merge to `i < n <= a.length` and
/// `a[i]` elides. The control drops the `n <= a.length` link, so the identical
/// access keeps its trap. Without the modelled loop both bail (equal counts).
#[test]
fn relational_do_while_loop_elides_under_the_dominating_length_bound() {
    let covered = workspace_root().join(DOWHILE_COVERED);
    let uncovered = workspace_root().join(DOWHILE_UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit do-while covered");
    let u = emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit do-while uncovered");

    assert!(
        oob_mentions(&u) > 0,
        "the control must carry the trap this measures against, or the \
         comparison proves nothing:\n{u}"
    );
    assert!(
        oob_mentions(&c) < oob_mentions(&u),
        "the modelled do-while must elide `a[i]` under `n <= a.length` the \
         control keeps:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_mentions(&c),
        oob_mentions(&u),
    );
}
