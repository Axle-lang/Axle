//! IR-text guard: the shipped `StringBuilder` grows with an explicit copy.
//!
//! `hir_passes::idioms::realloc_idiom` folds that copy into a `realloc` in a
//! user compile, and a stdlib build refuses to rewrite the outlined growth tail.
//! The fold would withdraw `!invariant.load` from length loads only in the
//! compilation that holds it, while a user program reads the builder's buffer
//! length under the claim that the header never changes. The guard pins the
//! absence from both sides: the tail is in the module, and no grow call is.

use axle_codegen::OptLevel;
use axle_common::abi::symbol;

use super::support::{call_needle, emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/strings/string_builder_grow_keeps_its_copy.axle";

#[test]
fn test_string_builder_reserve_tail_keeps_its_copy_loop() {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O1)
        .expect("O1 emit of the string builder growth sample");

    assert!(
        ir.lines()
            .any(|l| l.starts_with("define") && l.contains("reserve$tail")),
        "the growth tail must be in the module, or the absence below is vacuous:\n{ir}"
    );
    assert!(
        !ir.contains(&call_needle(symbol::BUFFER_REALLOC)),
        "a stdlib build must not fold the builder's grow into a realloc — a user \
         program's length loads would keep a claim the grow breaks:\n{ir}"
    );
}
