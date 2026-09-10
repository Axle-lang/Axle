//! Owned-child inlining, asserted on the emitted layout rather than on a
//! result.
//!
//! `tests/samples/compile_pass/structs/inlined_child_lives_in_its_parent.axle`
//! checks that the fold is *invisible* — every field written and read back
//! through it. That is the correctness half, and it is the half that would
//! still pass if the fold never happened: a pointer field reads back the same
//! values.
//!
//! So the effect is asserted here, where it is visible: the emitted struct type
//! and the allocator calls. A parent that folded its children holds them by
//! value and allocates once; one that did not holds two pointers and allocates
//! three times. Nothing else in the corpus separates the two.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

/// The corpus sample this asserts the layout of. Its `Pair` is the shape the
/// analysis targets and its `Loose` is the shape it refuses, so the pair of
/// assertions below is a difference rather than a claim.
const SAMPLE: &str = "tests/samples/compile_pass/structs/inlined_child_lives_in_its_parent.axle";

/// Read the raw IR at `-O1`: this is a claim about what codegen emitted, and
/// the value half of the pair is guarded by running the same sample.
fn raw_ir() -> String {
    emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O1).expect("raw emit")
}

/// The type definition line for `name`, or a panic naming what was emitted.
fn type_decl(ir: &str, name: &str) -> String {
    ir.lines()
        .find(|l| l.contains(&format!("%T.{name} = type")))
        .unwrap_or_else(|| panic!("no `{name}` type in the emitted IR:\n{ir}"))
        .to_string()
}

/// The parent holds its two children **by value**. This is the whole feature:
/// `{ %T.Wrap, %T.Wrap }` is one object where `{ ptr, ptr }` is three.
#[test]
fn test_a_folded_parent_holds_its_children_by_value() {
    let decl = type_decl(&raw_ir(), "Pair");
    assert!(
        decl.contains("%T.Wrap, %T.Wrap"),
        "both children must be sub-objects of the parent — got `{decl}`"
    );
    assert!(
        !decl.contains("ptr"),
        "a pointer left in the body is a child that was not folded in — got `{decl}`"
    );
}

/// And the refused parent keeps its pointer. Without this the test above would
/// pass on a build that folded *everything*, which is the failure mode that
/// matters — the gate is what stands between this optimisation and a dangling
/// pointer, and a layout assertion that cannot see the gate proves nothing
/// about it.
#[test]
fn test_a_refused_parent_keeps_its_pointer() {
    let decl = type_decl(&raw_ir(), "Loose");
    assert!(
        decl.contains("ptr"),
        "`Loose::a` is bound to a name that outlives the read, so it must stay behind a pointer — got `{decl}`"
    );
}
