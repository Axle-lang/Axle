//! IR-text guard: a launch whose target cannot raise boxes its result with no
//! `axle_has_exception` poll ahead of the box.
//!
//! The runtime discards the slot of a task that raised, so a box made behind a
//! raise is lost: the thunk asks first. The answer is known when sema proves the
//! target cannot raise, and the question is an opaque call LLVM never folds.
//!
//! Read on the **raw** module, where the region that skips the box carries its
//! labels.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const QUIET: &str = "tests/samples/compile_pass/concurrency/spawn_struct_return.axle";
const RAISING: &str = "tests/samples/compile_pass/concurrency/spawn_struct_return_may_throw.axle";

/// What the launch thunk of one module holds.
struct ThunkShape {
    boxes: bool,
    skips_the_box_on_a_raise: bool,
}

impl ThunkShape {
    fn of(sample: &str) -> Self {
        let ir = emit_ir_raw(&workspace_root().join(sample), OptLevel::O1)
            .unwrap_or_else(|e| panic!("raw emit {sample}: {e}"));
        Self {
            boxes: ir.contains("spawn_ret_box_alloc"),
            skips_the_box_on_a_raise: ["thunk.composite.throw", "thunk.composite.merge"]
                .iter()
                .all(|block| ir.contains(block)),
        }
    }
}

#[test]
fn test_launch_of_a_target_that_cannot_raise_boxes_without_a_poll() {
    let thunk = ThunkShape::of(QUIET);
    assert!(
        thunk.boxes,
        "the sample must return a value that needs a box"
    );
    assert!(
        !thunk.skips_the_box_on_a_raise,
        "no exception can be pending behind the value"
    );
}

/// The control: without it, a compiler that never asks would pass.
#[test]
fn test_launch_of_a_target_that_may_raise_keeps_the_poll() {
    let thunk = ThunkShape::of(RAISING);
    assert!(thunk.boxes, "the control must box its value too");
    assert!(
        thunk.skips_the_box_on_a_raise,
        "a box made behind a raise is never read and never freed"
    );
}
