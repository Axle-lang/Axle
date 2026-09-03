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
//! Both signals are asserted, because they fail apart: a `field_len` that
//! stops folding leaves the header loads in, and a `bounds_dom` that stops
//! keying on the constant leaves the traps in. Read on the **raw**
//! (pre-pipeline) module — the `-O1` pipeline's `early-cse` proves some of
//! this by itself on samples this small, and would elide the control's guards
//! too.

use super::support::{emit_ir_raw, workspace_root};
use axle_codegen::OptLevel;

const CONST_CAP: &str = "tests/samples/compile_pass/optimize/field_len_const_capacity.axle";
const RUNTIME_CAP: &str = "tests/samples/compile_pass/optimize/field_len_runtime_capacity.axle";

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
