//! IR-text guard for dominance + affine-coverage bounds-check elision
//! (`axle_sema_passes::hir_analyses::bounds_redundancy`).
//!
//! The pass stamps `BoundsCheckPolicy::Elided` on an `arr[v + kA]` guard that
//! an earlier, dominating `arr[v + kD]` guard (`kD >= kA`) on the same
//! never-rebound base already covers, given `v` is proven non-negative.
//! Codegen then emits the bare GEP with no `axle_panic_oob` trap for the
//! elided access.
//!
//! The two samples index the same dynamic `i32[]` (whose length `range`
//! cannot fold statically, so this pass is the only elider) with the same
//! three constant indices `{0, 1, 2}` — differing only in order:
//!
//!   * `bounds_redundancy_covered.axle` reads `a[2] + a[0] + a[1]` — the
//!     widest index first, so its guard covers the two narrower reads and two
//!     of the three `axle_panic_oob` traps fold away.
//!   * `bounds_redundancy_uncovered.axle` reads `a[0] + a[1] + a[2]` — the
//!     narrowest first, which covers nothing, so all three traps survive.
//!
//! The discriminating signal is therefore the *relative* trap count: the
//! covered sample must carry strictly fewer `axle_panic_oob` traps than the
//! uncovered control. Compared at O1 so LLVM's own optimiser cannot merge or
//! delete guards behind the pass's back.
//! Read on the **raw** (pre-pipeline) module. What this asserts is what *our*
//! passes proved, and the `-O1` pipeline runs `early-cse`, which proves some
//! of it by itself on samples this small — it elides the control's guards too,
//! and the comparison stops separating the two. The raw module is the one place
//! only sema has acted.

use axle_common::abi::symbol;

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const COVERED: &str = "tests/samples/compile_pass/optimize/bounds_redundancy_covered.axle";
const UNCOVERED: &str = "tests/samples/compile_pass/optimize/bounds_redundancy_uncovered.axle";

/// Count the `axle_panic_oob` mentions in the IR — one per surviving guard
/// (plus the single shared `declare`, which cancels out when the two samples
/// are compared).
fn oob_mentions(ir: &str) -> usize {
    ir.matches(&format!("@{}", symbol::PANIC_OOB)).count()
}

#[test]
fn bounds_redundancy_wide_first_elides_covered_guards() {
    let covered = workspace_root().join(COVERED);
    let uncovered = workspace_root().join(UNCOVERED);
    let c = emit_ir_raw(&covered, OptLevel::O1).expect("O1 emit covered");
    let u = emit_ir_raw(&uncovered, OptLevel::O1).expect("O1 emit uncovered");

    // Both samples declare `axle_panic_oob` once and would, without the pass,
    // guard all three accesses. Wide-first coverage removes two guards the
    // narrow-first order keeps, so the covered sample has strictly fewer
    // mentions.
    assert!(
        oob_mentions(&c) < oob_mentions(&u),
        "wide-first coverage must elide guards the narrow-first order keeps:\n\
         covered mentions = {}, uncovered mentions = {}\ncovered IR:\n{c}\nuncovered IR:\n{u}",
        oob_mentions(&c),
        oob_mentions(&u),
    );
}
