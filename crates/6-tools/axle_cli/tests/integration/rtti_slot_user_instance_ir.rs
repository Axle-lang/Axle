//! IR-text guard: a generic stdlib instantiation emitted entirely in the user
//! module carries no RTTI header, and a class whose tag is read still does.
//!
//! `HashMap<i64, i64>` has no base, no trait and no `is` use, and every one of
//! its methods is defined in the user module, so no compiled stdlib code shares
//! its layout. Forcing a header on it stores a tag nothing reads on every
//! construction. The control half keeps the check honest in the other
//! direction: a user class dispatched through a trait keeps its tag store, so a
//! pass that stamped every class `Tagless` would pass the first assertion and
//! fail the second.
//!
//! Read on the **raw** (pre-pipeline) module at `-O0`, where the tag stores have
//! not yet been folded or dropped by LLVM.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const MAP_SAMPLE: &str =
    "tests/samples/compile_pass/stdlib/collections/hashmap_i64_accumulate.axle";
const TRAIT_SAMPLE: &str = "tests/samples/compile_pass/generics/trait_typed_array_param.axle";

fn tag_stores(ir: &str) -> usize {
    ir.lines().filter(|l| l.contains("rtti_tag_ptr")).count()
}

#[test]
fn test_user_hashmap_instance_stores_no_rtti_tag() {
    let ir = emit_ir_raw(&workspace_root().join(MAP_SAMPLE), OptLevel::O0)
        .expect("O0 emit of the HashMap<i64, i64> sample");

    assert!(
        ir.contains("HashMap"),
        "the sample must instantiate the map, or this test covers nothing — IR:\n{ir}"
    );
    assert_eq!(
        tag_stores(&ir),
        0,
        "a user-module `HashMap<i64, i64>` has no reader for its `__type_id` slot, \
         so no tag slot is addressed — IR:\n{ir}"
    );
}

#[test]
fn test_trait_dispatched_class_still_stores_its_rtti_tag() {
    let ir = emit_ir_raw(&workspace_root().join(TRAIT_SAMPLE), OptLevel::O0)
        .expect("O0 emit of the trait-dispatch sample");

    assert!(
        tag_stores(&ir) > 0,
        "trait dispatch reads the tag, so the implementers must still stamp it — IR:\n{ir}"
    );
}
