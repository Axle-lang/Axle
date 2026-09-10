//! Field packing, asserted on the emitted layout rather than on a result.
//!
//! `tests/samples/compile_pass/structs/packed_field_order_round_trips.axle`
//! checks that the permutation is *invisible* — every field written and read
//! back through it. That is the correctness half, and it is the half that would
//! still pass if the packing never happened: an identity permutation is also
//! invisible.
//!
//! So the effect is asserted here, where it is visible: the emitted struct type
//! itself. A type declared narrow-wide-narrow must come out wide-first, and a
//! class must keep its `__type_id` header in front of the packing rather than
//! inside it — the two displacements compose, and composing them the other way
//! would put a user field where every RTTI read expects the tag.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

/// The corpus sample this asserts the layout of. Its `Mixed` and `Boxed` are
/// both declared narrow-wide-narrow, which is what makes the assertions
/// meaningful: a type already in descending order would pass whether or not
/// anything ran.
const SAMPLE: &str = "tests/samples/compile_pass/structs/packed_field_order_round_trips.axle";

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

/// A value struct declared `i8, i64, i8, i32, bool` is emitted widest-first,
/// the three narrow fields trailing in declaration order.
#[test]
fn test_mixed_struct_is_emitted_widest_first() {
    let decl = type_decl(&raw_ir(), "Mixed");
    assert!(
        decl.contains("{ i64, i32, i8, i8, i1 }"),
        "the widest field must lead the emitted body — got `{decl}`"
    );
}

/// A class packs its user fields and leaves its header alone. Whether the
/// header is there at all is `rtti_layout`'s call, so both shapes are accepted
/// — what is asserted is that the user fields are packed either way, and that
/// the tag, when present, is still in front of them.
#[test]
fn test_packed_class_keeps_its_header_in_front() {
    let decl = type_decl(&raw_ir(), "Boxed");
    let packed_fields = "i64, i64, i32, i8, i1";
    let with_header = format!("{{ i32, {packed_fields} }}");
    let tagless = format!("{{ {packed_fields} }}");
    assert!(
        decl.contains(&with_header) || decl.contains(&tagless),
        "the user fields must be packed, with any tag still leading — got `{decl}`"
    );
}
