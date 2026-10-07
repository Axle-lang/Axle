//! How many times a function releases one `Shared<T>` object, read off the
//! emitted IR.
//!
//! Two bindings that alias one allocation each hold a share, so only the second
//! of their releases can be the one that reaches zero. `drop_insertion` stamps
//! the first of them `LastDrop::RuledOut` and codegen emits its decrement alone:
//! the object is freed once, by the release that can actually free it, and
//! nothing follows that free with a touch of the block it freed — which is what
//! "the release chain is terminal" means, and what a second `axle_shared_dealloc`
//! reachable from the same function would break.
//!
//! Read raw (`emit_ir_raw`): the operand is what codegen emitted, and the count
//! is of what it emitted, not of what the optimiser kept.

use std::path::Path;

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

/// Two bindings over one `Shared<Node>`, both released at the frame's exit.
const TWO_OWNERS: &str =
    "tests/samples/compile_pass/memory/shared_alias_read_twice_keeps_its_pair.axle";

fn raw(sample: &str) -> String {
    let path = workspace_root().join(sample);
    emit_ir_raw(&path, OptLevel::O0)
        .unwrap_or_else(|e| panic!("{} must compile: {e:?}", Path::new(sample).display()))
}

/// A `declare` carries no `call void`, so a bare occurrence count is over call
/// sites only — which is the question: how many releases the program can run.
fn release_sites(ir: &str) -> usize {
    ir.matches("call void @axle_shared_dealloc(").count()
}

/// The last-drop test survives the elision only where a release can reach zero.
#[test]
fn test_two_owners_of_one_object_leave_one_release_site() {
    let ir = raw(TWO_OWNERS);
    assert_eq!(
        release_sites(&ir),
        1,
        "the object must be freed by the release that can free it, and only \
         there — IR:\n{ir}"
    );
}

/// Non-vacuity, and the half that matters: both releases still decrement, so
/// the elision removed the last-drop test and not the release it belongs to.
#[test]
fn test_the_ruled_out_release_still_decrements() {
    let ir = raw(TWO_OWNERS);
    let decrements = ir.matches("atomicrmw sub").count();
    assert!(
        decrements >= 2,
        "both bindings still release their share — a count that never drops is \
         a leak, not an elision: {decrements} decrement(s) in\n{ir}"
    );
}
