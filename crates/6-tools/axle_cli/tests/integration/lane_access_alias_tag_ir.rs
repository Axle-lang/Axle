//! IR-text guard: a lane load or store states its buffer's alias class, and
//! only where sema lets the bytes state a type.
//!
//! An untagged access may alias anything, so an untagged lane store forces
//! every object field read after it to be reloaded — a buffer pointer held in
//! a field included. Tagged with the element type, as a scalar `buf[i]` is,
//! the store aliases the buffer's elements alone. A byte lane is `align 1` and
//! wider than a byte, the shape the plain tag door refuses, so it takes the
//! byte-buffer door; a buffer reached through a raw pointer takes no tag at
//! all.
//!
//! Read on the **raw** module at `-O0`, where each builtin is still its own
//! access through a `vec.gep` address.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/simd/lane_access_alias_tag.axle";

/// The lane loads and stores of `function`: the accesses whose address is a
/// `vec.gep`, the one the vector memory builtins compute.
fn lane_accesses<'a>(ir: &'a str, function: &str) -> Vec<&'a str> {
    let head = format!("@{function}(");
    let body: Vec<&str> = ir
        .lines()
        .skip_while(|l| !(l.starts_with("define") && l.contains(&head)))
        .take_while(|l| *l != "}")
        .collect();
    assert!(!body.is_empty(), "no definition of `{function}`");
    body.into_iter()
        .filter(|l| l.contains("ptr %vec.gep") && (l.contains("load <") || l.contains("store <")))
        .collect()
}

#[test]
fn test_lane_access_declared_buffer_carries_the_element_tag() {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O0)
        .expect("O0 emit of the lane alias tag sample");
    let accesses = lane_accesses(&ir, "declaredLanes");
    assert_eq!(
        accesses.len(),
        4,
        "`declaredLanes` has a byte load and store and a word load and store: {accesses:#?}"
    );
    for access in accesses {
        assert!(
            access.contains("!tbaa"),
            "a lane access over a declared buffer carries no alias tag: {access}"
        );
    }
}

#[test]
fn test_lane_access_through_a_raw_pointer_carries_no_tag() {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O0)
        .expect("O0 emit of the lane alias tag sample");
    let accesses = lane_accesses(&ir, "lanesThroughPointer");
    assert_eq!(
        accesses.len(),
        2,
        "`lanesThroughPointer` has one byte load and one byte store: {accesses:#?}"
    );
    for access in accesses {
        assert!(
            !access.contains("!tbaa"),
            "a lane access through a raw pointer states the type of bytes it cannot vouch for: {access}"
        );
    }
}
