//! IR-text guard for the class-field element count
//! (`axle_sema_passes::hir_analyses::field_len`) and the constant-length coverage it
//! unlocks in `axle_sema_passes::hir_analyses::bounds_dom`.
//!
//! The samples below are the same class with the same three same-capacity
//! buffers and the same three stores through one index. They differ in where
//! the capacity comes from.
//!
//!   * `field_len_const_capacity.axle` sizes every buffer from a `const`, so
//!     every write to each field allocates the same compile-time count. The
//!     access reads `HirLenSource::Const(n)` — codegen compares against an
//!     integer instead of loading each buffer's header — and because a
//!     constant-length guard is `icmp uge idx, n` with no base in it, the
//!     first store's guard covers the other two.
//!   * `field_len_runtime_capacity.axle` sizes them from a constructor
//!     argument that is genuinely runtime (read out of a heap buffer). No count
//!     folds, the stamp stays `Header`, each guard loads its own buffer's
//!     length, and all three survive.
//!
//! A third sample, `field_len_ctor_param_capacity.axle`, is the same class with
//! the capacity arriving as a constructor argument that **every construction
//! site supplies as the same constant** — the shape the fold now covers: the
//! count is a property of the class even though it lives at the sites rather
//! than in the constructor body. It must reach the same all-folded IR as the
//! first sample, and one site that passed a runtime value would disqualify it.
//!
//! A fourth sample, `field_len_computed_capacity.axle`, is the same class with
//! the capacity *computed* — `LANES * BLOCK`, `2 * TABLE_SPAN` (which lowering
//! strength-reduces to a shift) and a literal — so the count fold is exercised
//! through the interval domain's own transfer rather than on a bare constant
//! read. It must reach the same all-folded IR as the first sample; the same
//! literal-shaped capacity is what a corpus never actually writes.
//!
//! A fifth sample, `field_len_native_reachable_class_declines.axle`, is the
//! same const-capacity shape with one `extern "C"` free function taking the
//! class. The premise the pass stamps is "every write is seen", and such a
//! function's body is not in the HIR — so the fold must not happen, and the
//! header loads must come back. It is the channel a `kind.class()` lookup
//! cannot see: the shim owns nothing and is in no class's method list.
//!
//! A sixth sample, `field_len_array_literal_capacity.axle`, fills the fields from
//! locals declared with array literals of two lengths: the count is the
//! literal's, so it must fold like a `new T[N]` does.
//!
//! Both signals are asserted, because they fail apart: a `field_len` that
//! stops folding leaves the header loads in, and a `bounds_dom` that stops
//! keying on the constant leaves the traps in. Read on the **raw**
//! (pre-pipeline) module — the `-O1` pipeline's `early-cse` proves some of
//! this by itself on samples this small, and would elide the control's guards
//! too.

use axle_common::abi::symbol;

use axle_codegen::OptLevel;
use axle_codegen_lowering::labels;

use super::support::{emit_ir_raw, workspace_root};

const CONST_CAP: &str = "tests/samples/compile_pass/optimize/field_len_const_capacity.axle";
const COMPUTED_CAP: &str = "tests/samples/compile_pass/optimize/field_len_computed_capacity.axle";
const CTOR_PARAM_CAP: &str =
    "tests/samples/compile_pass/optimize/field_len_ctor_param_capacity.axle";
const LITERAL_CAP: &str =
    "tests/samples/compile_pass/optimize/field_len_array_literal_capacity.axle";
const RUNTIME_CAP: &str = "tests/samples/compile_pass/optimize/field_len_runtime_capacity.axle";
const NATIVE_REACHABLE: &str =
    "tests/samples/compile_pass/optimize/field_len_native_reachable_class_declines.axle";

/// Mentions of the out-of-bounds trap — one per surviving guard, plus the
/// single shared `declare`, which cancels out between the two samples.
fn oob_mentions(ir: &str) -> usize {
    ir.matches(&format!("@{}", symbol::PANIC_OOB)).count()
}

/// Element counts of the two literals the array-literal sample fills its fields
/// from, in the sample's declaration order.
const NEAR_CAPACITY: u64 = 8;
const FAR_CAPACITY: u64 = 16;

/// The constants the unsigned bound compares of `ir` test an index against: a
/// folded count is an integer operand of the compare, a `Header` one a loaded
/// value, which parses to nothing.
fn constant_guard_bounds(ir: &str) -> Vec<u64> {
    ir.lines()
        .filter(|line| line.contains("icmp uge"))
        .filter_map(|line| {
            let operand = line.rsplit(',').next()?;
            operand.split_whitespace().next()?.parse().ok()
        })
        .collect()
}

/// Header-length loads — the `[capacity | length]` word a `Header` guard reads
/// at `ptr - 8`. A folded constant needs none.
fn header_loads(ir: &str) -> usize {
    ir.matches(&format!("%{}", labels::LL_IDX_LEN_LOAD)).count()
}

#[test]
fn test_field_len_const_capacity_folds_the_length_and_shares_one_guard() {
    let folded = emit_ir_raw(&workspace_root().join(CONST_CAP), OptLevel::O1)
        .expect("O1 emit of the const-capacity sample");
    let control = emit_ir_raw(&workspace_root().join(RUNTIME_CAP), OptLevel::O1)
        .expect("O1 emit of the runtime-capacity sample");

    // Non-vacuity: the control must actually carry the guards and the header
    // loads this compares against, or a green result would mean "compared
    // nothing".
    assert!(
        header_loads(&control) > 0 && oob_mentions(&control) > 1,
        "the runtime-capacity control must keep its header loads and its \
         guards, else this test compares nothing:\n{control}"
    );

    assert_eq!(
        header_loads(&folded),
        0,
        "a folded constant count leaves no header load to make:\n{folded}"
    );
    assert!(
        oob_mentions(&folded) < oob_mentions(&control),
        "one constant-length guard must cover the same-length buffers beside \
         it: folded = {}, control = {}\nfolded IR:\n{folded}",
        oob_mentions(&folded),
        oob_mentions(&control),
    );
}

/// A capacity written as an expression folds exactly as far as one written as a
/// named constant.
///
/// The count is the same number either way; what differs is that the expression
/// reaches the fold as an `ArithBinary` (or, after strength reduction, a
/// `BitBinary`) whose value must come out of the interval domain rather than
/// straight off a literal. Refusing those nodes leaves every real capacity in a
/// corpus — they are almost all products — stamped `Header`, and the fold's
/// benefit is lost on precisely the shapes that need it.
#[test]
fn test_field_len_computed_capacity_folds_like_a_named_constant() {
    let named = emit_ir_raw(&workspace_root().join(CONST_CAP), OptLevel::O1)
        .expect("O1 emit of the const-capacity sample");
    let computed = emit_ir_raw(&workspace_root().join(COMPUTED_CAP), OptLevel::O1)
        .expect("O1 emit of the computed-capacity sample");
    let control = emit_ir_raw(&workspace_root().join(RUNTIME_CAP), OptLevel::O1)
        .expect("O1 emit of the runtime-capacity sample");

    // Non-vacuity, as above: the computed sample must sit against a control
    // that genuinely carries the header loads and the guards.
    assert!(
        header_loads(&control) > 0 && oob_mentions(&control) > 1,
        "the runtime-capacity control must keep its header loads and its \
         guards, else this test compares nothing:\n{control}"
    );

    assert_eq!(
        header_loads(&computed),
        0,
        "a computed capacity folds to the same constant a named one does, \
         leaving no header load to make:\n{computed}"
    );
    assert_eq!(
        oob_mentions(&computed),
        oob_mentions(&named),
        "the computed capacity must collapse its guards exactly as far as the \
         named one does: computed = {}, named = {}\ncomputed IR:\n{computed}",
        oob_mentions(&computed),
        oob_mentions(&named),
    );
}

/// A capacity that arrives as a constructor argument folds when every
/// construction site passes the same compile-time constant.
///
/// The count is not in the constructor body — it lives at the sites — so the
/// fold rests on enumerating them: every `new Rows(…)` in the program must
/// supply the same constant. This sample has one site at `64`, so the field's
/// length is `64` in every instance that will exist, exactly as the
/// locally-computed constant is. `field_len_runtime_capacity.axle` is the
/// control, whose argument is genuinely runtime.
#[test]
fn test_field_len_ctor_param_capacity_folds_when_every_site_agrees() {
    let folded = emit_ir_raw(&workspace_root().join(CTOR_PARAM_CAP), OptLevel::O1)
        .expect("O1 emit of the constructor-parameter sample");
    let control = emit_ir_raw(&workspace_root().join(RUNTIME_CAP), OptLevel::O1)
        .expect("O1 emit of the runtime-capacity sample");

    // Non-vacuity: the control must actually carry the guards and the header
    // loads this compares against, or a green result would mean "compared
    // nothing".
    assert!(
        header_loads(&control) > 0 && oob_mentions(&control) > 1,
        "the runtime-capacity control must keep its header loads and its \
         guards, else this test compares nothing:\n{control}"
    );

    assert_eq!(
        header_loads(&folded),
        0,
        "a constructor-parameter capacity every site agrees on folds, leaving \
         no header load to make:\n{folded}"
    );
    assert!(
        oob_mentions(&folded) < oob_mentions(&control),
        "one constant-length guard must cover the same-length buffers beside \
         it: folded = {}, control = {}\nfolded IR:\n{folded}",
        oob_mentions(&folded),
        oob_mentions(&control),
    );
}

/// A class an `extern "C"` free function can reach keeps its header reads.
///
/// The count is right at every write this scan sees; what it cannot see is the
/// shim's body, which may free the field and store a shorter buffer back. Fold
/// it anyway and the guard compares against the constructor's number while the
/// access addresses through an `inbounds` GEP for memory that is not
/// there — an out-of-bounds read the optimiser is then entitled to assume
/// cannot happen, which is worse than an unguarded one.
#[test]
fn test_field_len_declines_a_class_a_native_free_function_can_reach() {
    let declined = emit_ir_raw(&workspace_root().join(NATIVE_REACHABLE), OptLevel::O1)
        .expect("O1 emit of the native-reachable sample");

    assert!(
        header_loads(&declined) > 0,
        "a class named in the signature of a function whose body is not in the HIR must keep reading each buffer's own header — the shim is free to have replaced it:
{declined}"
    );
}

/// A field filled from a local array literal has the literal's length, so its
/// guards read no header word, where the same fields built at run time do, and
/// each field's guard tests its own literal's count.
#[test]
fn test_field_len_array_literal_capacity_folds_the_length() {
    let literal = emit_ir_raw(&workspace_root().join(LITERAL_CAP), OptLevel::O1)
        .expect("O1 emit of the array-literal sample");
    let control = emit_ir_raw(&workspace_root().join(RUNTIME_CAP), OptLevel::O1)
        .expect("O1 emit of the runtime-capacity sample");

    assert!(
        header_loads(&control) > 0 && oob_mentions(&control) > 1,
        "the runtime-capacity control must keep its header loads and its \
         guards, else this test compares nothing:\n{control}"
    );
    assert_eq!(
        header_loads(&literal),
        0,
        "a field filled from an array literal has its length as a constant, \
         leaving no header load to make:\n{literal}"
    );
    assert!(
        oob_mentions(&literal) > 1,
        "the guards survive as constant compares, else the bounds below are \
         read from nothing:\n{literal}"
    );

    let bounds = constant_guard_bounds(&literal);
    assert!(
        bounds.contains(&NEAR_CAPACITY) && bounds.contains(&FAR_CAPACITY),
        "each field's guard tests its own literal's count \
         ({NEAR_CAPACITY} and {FAR_CAPACITY}), found {bounds:?}:\n{literal}"
    );
}
