//! A `bool` element is written as a tagged byte, never as a bare `i1`.
//!
//! The unchecked store is the single write path for an array element, and the
//! type sema stamps on it is what codegen hands `typed_store`. Two readers
//! consume that type and both fail silently on the wrong answer: the TBAA tree
//! keys on it, and a type it cannot classify yields no tag, so the store aliases
//! everything for GVN, LICM and DSE; and `array_storage::widen_to_storage`
//! decides the `bool` → byte widening from it, so a mis-typed store writes an
//! `i1` into a byte slot with its upper seven bits undefined by the LangRef.
//!
//! Neither shows as a wrong answer — the sample exits `0` either way, at `-O1`
//! and `-O3` — so the emitted IR is the only place the difference is visible.
use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/bool_element_store_is_a_tagged_byte.axle";

/// Read the raw IR: this is a claim about what codegen emitted, and the `-O1`
/// pipeline's `mem2reg` / `sroa` would fold the constant-valued stores away
/// before the assertion could see their width.
fn raw_ir() -> String {
    emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O1).expect("raw emit")
}

/// The width half. The sample writes five `bool` elements — two through
/// `ArrayList.set`, two through `setUnchecked`, one through `ArrayList.add` —
/// and not one of them may reach storage at `i1` width.
#[test]
fn test_bool_element_store_is_widened_to_a_byte() {
    let ir = raw_ir();
    let bare: Vec<&str> = ir
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("store i1 "))
        .collect();
    assert!(
        bare.is_empty(),
        "a `bool` element sits in a byte, so its store is a byte store — an \
         `i1` store into that slot leaves seven bits undefined:\n{}",
        bare.join("\n")
    );
}

/// The alias half, and the discriminating one: widening the value without
/// typing the store would satisfy the assertion above while still emitting an
/// untagged `store i8`.
#[test]
fn test_bool_element_store_carries_its_alias_tag() {
    let ir = raw_ir();
    let stores: Vec<&str> = ir
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("store i8 "))
        .collect();
    assert!(
        stores.len() >= 3,
        "the sample's `bool` writes must survive as byte stores for this guard \
         to be testing anything:\n{ir}"
    );
    let untagged: Vec<&&str> = stores.iter().filter(|l| !l.contains("!tbaa")).collect();
    assert!(
        untagged.is_empty(),
        "every element store carries the element's alias class — an untagged \
         store is one every optimisation must assume aliases all memory:\n{:?}",
        untagged
    );
}
