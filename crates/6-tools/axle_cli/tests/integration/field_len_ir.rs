//! IR-text guard for the class-field element count
//! (`axle_sema::hir_analyses::field_len`) and the constant-length coverage it
//! unlocks in `axle_sema::hir_analyses::bounds_dom`.
//!
//! The two samples are the same class with the same three same-capacity
//! buffers and the same three stores through one index. They differ in one
//! thing: where the capacity comes from.
//!
//!   * `field_len_const_capacity.axle` sizes every buffer from a `const`, so
//!     every write to each field allocates the same compile-time count. The
//!     access reads `HirLenSource::Const(n)` — codegen compares against an
//!     integer instead of loading each buffer's header — and because a
//!     constant-length guard is `icmp uge idx, n` with no base in it, the
//!     first store's guard covers the other two.
//!   * `field_len_runtime_capacity.axle` sizes them from a constructor
//!     argument. No count folds, the stamp stays `Header`, each guard loads
//!     its own buffer's length, and all three survive.
//!
//! A third sample, `field_len_native_reachable_class_declines.axle`, is the
//! same const-capacity shape with one `extern "C"` free function taking the
//! class. The premise the pass stamps is "every write is seen", and such a
//! function's body is not in the HIR — so the fold must not happen, and the
//! header loads must come back. It is the channel a `kind.class()` lookup
//! cannot see: the shim owns nothing and is in no class's method list.
//!
//! Both signals are asserted, because they fail apart: a `field_len` that
//! stops folding leaves the header loads in, and a `bounds_dom` that stops
//! keying on the constant leaves the traps in. Read on the **raw**
//! (pre-pipeline) module — the `-O1` pipeline's `early-cse` proves some of
//! this by itself on samples this small, and would elide the control's guards
//! too.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const CONST_CAP: &str = "tests/samples/compile_pass/optimize/field_len_const_capacity.axle";
const RUNTIME_CAP: &str = "tests/samples/compile_pass/optimize/field_len_runtime_capacity.axle";
const NATIVE_REACHABLE: &str =
    "tests/samples/compile_pass/optimize/field_len_native_reachable_class_declines.axle";

/// Mentions of the out-of-bounds trap — one per surviving guard, plus the
/// single shared `declare`, which cancels out between the two samples.
fn oob_mentions(ir: &str) -> usize {
    ir.matches("@axle_panic_oob").count()
}

/// Header-length loads — the `[capacity | length]` word a `Header` guard reads
/// at `ptr - 8`. A folded constant needs none.
fn header_loads(ir: &str) -> usize {
    ir.matches("%idx.len").count()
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

/// A class an `extern "C"` free function can reach keeps its header reads.
///
/// The count is right at every write this scan sees; what it cannot see is the
/// shim's body, which may free the field and store a shorter buffer back. Fold
/// it anyway and the guard compares against the constructor's number while the
/// access addresses through an `inbounds` GEP for memory that is no longer
/// there — an out-of-bounds read the optimiser is then entitled to assume
/// cannot happen, which is worse than an unguarded one.
#[test]
fn test_field_len_declines_a_class_a_native_free_function_can_reach() {
    let declined = emit_ir_raw(&workspace_root().join(NATIVE_REACHABLE), OptLevel::O1)
        .expect("O1 emit of the native-reachable sample");

    assert!(
        header_loads(&declined) > 0,
        "a class named in the signature of a function whose body is not in the          HIR must keep reading each buffer's own header — the shim is free to          have replaced it:
{declined}"
    );
}
