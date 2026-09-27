//! IR-text guard: a class stamped `Tagless` gets its struct-path TBAA node.
//!
//! Three class layouts exist — a leading `__type_id` header, a trailing tag
//! (throwables), and no tag at all (`RttiLayout::Tagless`). The descriptor
//! checks the LLVM slot count against the layout it reconstructs and refuses
//! the struct on a mismatch. Reading "no leading header" as "trailing tag"
//! would make every tagless class expect one slot too many, so the refusal
//! would fire for exactly the monomorphic classes path-aware TBAA pays off on:
//! their field stores would carry the flat scalar tag, and may-alias every
//! array element of the same type.
//!
//! Read on the **raw** (pre-pipeline) module at `-O0`, where field accesses
//! stay in memory and keep their tags.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

/// `Box` there is a plain class used only concretely, so sema stamps it
/// `Tagless` and codegen lays it out as `{ i32, i32 }`.
const SAMPLE: &str = "tests/samples/compile_pass/optimize/tbaa_field_path.axle";

#[test]
fn test_tbaa_tagless_class_gets_a_struct_path_node() {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O0)
        .expect("O0 emit of the struct-path TBAA sample");

    assert!(
        ir.contains("%T.Box = type { i32, i32 }"),
        "the guard reads a tagless layout and `Box` is not one, so this test \
         does not cover the case it was written for"
    );
    let node = ir
        .lines()
        .find(|l| l.contains("!\"axle_struct.Box\""))
        .unwrap_or_else(|| panic!("no struct-path node for the tagless class `Box`"));
    assert!(
        node.contains("i64 0") && node.contains("i64 4"),
        "`Box`'s node must describe both fields, at offsets 0 and 4: {node}"
    );
}
