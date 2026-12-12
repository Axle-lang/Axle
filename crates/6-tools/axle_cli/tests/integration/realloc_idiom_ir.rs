//! The stamped buffer grow reaches emission.
//!
//! `hir_passes::idioms::realloc_idiom` folds an allocation / copy / free into one
//! stamped [`axle_hir::expr::HirNewArray::supersedes`], **deleting** the copy and
//! the free on the strength of the allocator carrying the contents across. The
//! two halves fail invisibly through each other: a stamp codegen never reads
//! looks exactly like a shape sema never recognised, and both leave a program
//! that compiles. What distinguishes them is whether the buffer grow is in the module.
//!
//! That is not hypothetical. The recogniser once ran during the **stdlib build**,
//! where the rewrite was baked into the serialised `generic_body` while the
//! `#[serde(skip)]` stamp was not — so every user compile received a container
//! whose grow copied nothing, and no later run could recognise the idiom again
//! because the copy and the free it keys on were the ones already deleted.
//! Nothing in the IR count would have shown it; the run corpus did, and
//! `realloc_growth.axle` is its permanent form.

use axle_common::abi::symbol;

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const GROWTH: &str = "tests/samples/compile_pass/optimize/realloc_growth.axle";
const PUBLISHED: &str = "tests/samples/compile_pass/optimize/realloc_growth_published.axle";
const ARRAYLIST: &str = "tests/samples/compile_pass/stdlib/collections/arraylist_i64_fill_sum.axle";

/// A hand-written grow must reach the allocator as one grow call, with the
/// copy and the free it subsumes gone from the module.
#[test]
fn realloc_idiom_folds_a_hand_written_grow_into_one_call() {
    let ir = emit_ir(&workspace_root().join(GROWTH), OptLevel::O1).expect("O1 emit realloc growth");

    assert!(
        ir.contains(&format!("@{}", symbol::BUFFER_REALLOC)),
        "the stamped allocation must grow the block through the runtime grow call:\n{ir}"
    );
    assert!(
        !ir.contains("call void @free("),
        "the free the fold subsumes must be gone — the grow releases the old \
         block itself, so keeping it is a double free:\n{ir}"
    );
}

/// The other spelling of a grow: allocate into a temp, carry the prefix, then
/// publish the temp into the field. No binding of the old buffer exists in the
/// source — the release is a **reclaim the compiler splices in** ahead of the
/// field store, so the fold has to subsume a free that nothing in the program
/// text names. `realloc_growth_published.axle` already guards the run (a
/// surviving reclaim frees a block the grow consumed, a dropped copy loses the
/// prefix); this pins the emitted shape, which is what distinguishes "the fold
/// fired" from "the fold was never attempted and the scalar copy is simply
/// correct".
#[test]
fn realloc_idiom_folds_the_publish_a_temp_spelling() {
    let ir =
        emit_ir(&workspace_root().join(PUBLISHED), OptLevel::O1).expect("O1 emit published grow");

    assert!(
        ir.contains(&format!("@{}", symbol::BUFFER_REALLOC)),
        "the publish-a-temp grow must reach the allocator as one grow call:\n{ir}"
    );
    assert!(
        !ir.contains("call void @free("),
        "the spliced reclaim must be gone — the grow releases the old block \
         itself, so keeping it is a double free:\n{ir}"
    );
}

/// The same fold on a **generic stdlib container**, whose body is lowered once
/// at stdlib-build time and travels to this compile as a serialised
/// `generic_body`. It must arrive whole and be recognised *here* — the stamp
/// cannot cross that boundary, so the rewrite must not have happened before it.
#[test]
fn realloc_idiom_folds_a_carried_generic_container_body() {
    let ir =
        emit_ir(&workspace_root().join(ARRAYLIST), OptLevel::O1).expect("O1 emit arraylist fill");

    assert!(
        ir.contains(&format!("@{}", symbol::BUFFER_REALLOC)),
        "`ArrayList<i64>.__growTo` arrives as a carried generic body and must be \
         folded in this compile; no grow call means the idiom was either consumed \
         at stdlib-build time or never recognised:\n{ir}"
    );
}

/// A zeroed grow clears the tail from the copy count on, and a count of zero or
/// less copied nothing: the count is floored at zero first, or the tail would
/// start before the elements and clear the header.
#[test]
fn realloc_idiom_floors_the_preserved_count_before_clearing_the_tail() {
    let ir = super::support::raw_ir(GROWTH);
    assert!(
        ir.contains(&format!(
            "%{}",
            axle_codegen_lowering::labels::LL_REALLOC_PRESERVED_FLOOR
        )),
        "the tail clear must start from a count floored at zero:\n{ir}"
    );
}
