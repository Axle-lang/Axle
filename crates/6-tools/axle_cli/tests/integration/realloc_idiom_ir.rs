//! The stamped `realloc` reaches emission.
//!
//! `hir_passes::realloc_idiom` folds an allocation / copy / free into one
//! stamped [`axle_hir::HirMallocArray::supersedes`], **deleting** the copy and
//! the free on the strength of the allocator carrying the contents across. The
//! two halves fail invisibly through each other: a stamp codegen never reads
//! looks exactly like a shape sema never recognised, and both leave a program
//! that compiles. What distinguishes them is whether `realloc` is in the module.
//!
//! That is not hypothetical. The recogniser once ran during the **stdlib build**,
//! where the rewrite was baked into the serialised `generic_body` while the
//! `#[serde(skip)]` stamp was not — so every user compile received a container
//! whose grow copied nothing, and no later run could recognise the idiom again
//! because the copy and the free it keys on were the ones already deleted.
//! Nothing in the IR count would have shown it; the run corpus did, and
//! `realloc_growth.axle` is its permanent form.

use super::support::{emit_ir, workspace_root};
use axle_codegen::OptLevel;

const GROWTH: &str = "tests/samples/compile_pass/optimize/realloc_growth.axle";
const ARRAYLIST: &str = "tests/samples/compile_pass/stdlib/collections/arraylist_i64_fill_sum.axle";

/// A hand-written grow must reach the allocator as one `realloc`, with the
/// copy and the free it subsumes gone from the module.
#[test]
fn realloc_idiom_folds_a_hand_written_grow_into_one_realloc() {
    let ir = emit_ir(&workspace_root().join(GROWTH), OptLevel::O0).expect("O0 emit realloc growth");

    assert!(
        ir.contains("@realloc"),
        "the stamped allocation must grow the block through `realloc`:\n{ir}"
    );
    assert!(
        !ir.contains("call void @free("),
        "the free the fold subsumes must be gone — `realloc` releases the old \
         block itself, so keeping it is a double free:\n{ir}"
    );
}

/// The same fold on a **generic stdlib container**, whose body is lowered once
/// at stdlib-build time and travels to this compile as a serialised
/// `generic_body`. It must arrive whole and be recognised *here* — the stamp
/// cannot cross that boundary, so the rewrite must not have happened before it.
#[test]
fn realloc_idiom_folds_a_carried_generic_container_body() {
    let ir =
        emit_ir(&workspace_root().join(ARRAYLIST), OptLevel::O0).expect("O0 emit arraylist fill");

    assert!(
        ir.contains("@realloc"),
        "`ArrayList<i64>.__growTo` arrives as a carried generic body and must be \
         folded in this compile; no `realloc` means the idiom was either consumed \
         at stdlib-build time or never recognised:\n{ir}"
    );
}
