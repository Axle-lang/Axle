//! What a launch does with its arguments, read off the emitted IR.
//!
//! The arguments are evaluated at the launch site and packed into a heap block
//! the worker unpacks and frees. Whether the worker also releases the *value* an
//! argument names is the escape pass's stamp: a buffer whose last use is the
//! launch is transferred to the task, while a `Shared<T>` the frame still names
//! is co-owned and raised for it before the block is published.
//!
//! Both dispositions answer exactly like the frame-only ones, and a wrong one
//! shows only in the window where two tasks run at once — so the emitted IR is
//! what a guard on this has to read.
//!
//! Read raw (`emit_ir_raw`): the optimiser folds the thunk and the raise into
//! their callers before `emit_ir` sees them.

use axle_common::abi::symbol;

use super::support::{call_needle, function_bodies, raw_ir};

/// A `Shared<Node>` the launching frame keeps, handed to the task, over a gate
/// the task spins on — so the frame outlives the launch by construction.
const SHARED_ARGUMENT: &str =
    "tests/samples/compile_pass/concurrency/spawn_shared_argument_outlives_the_launching_frame.axle";

/// A buffer the frame fills, launches with, and never names again.
const HANDED_BUFFER: &str =
    "tests/samples/compile_pass/concurrency/spawn_buffer_last_used_by_the_launch_is_the_tasks.axle";

/// The frame a launch sits in, found by the door it calls rather than by name:
/// which function a transform left the launch in is not the property under test.
fn launch_frame(ir: &str, sample: &str) -> String {
    function_bodies(ir)
        .into_iter()
        .find(|body| body.contains(&call_needle(symbol::TASK_SPAWN_RELEASING)))
        .unwrap_or_else(|| panic!("{sample} launches no task:\n{ir}"))
}

/// The thunk a launch of `sample` runs.
fn thunk(ir: &str, sample: &str) -> String {
    function_bodies(ir)
        .into_iter()
        .find(|body| body.contains(&format!("@{}(", symbol::spawn_thunk_name(1))))
        .unwrap_or_else(|| panic!("{sample} builds no thunk:\n{ir}"))
}

/// A `Shared<T>` crossing a launch is stepped by an atomic, not by a plain
/// read-modify-write: the frame and the worker may touch the count from two
/// threads at once, and a torn step loses a reference or frees twice.
#[test]
fn test_a_shared_argument_handed_to_a_task_is_raised_atomically() {
    let ir = raw_ir(SHARED_ARGUMENT);
    let frame = launch_frame(&ir, SHARED_ARGUMENT);
    assert!(
        frame
            .lines()
            .any(|l| l.contains("atomicrmw add") && l.contains(", i32 ")),
        "the frame must raise the shared reference atomically:\n{frame}"
    );
}

/// The body that releases what a launch of `sample` handed over.
fn handed_release(ir: &str, sample: &str) -> String {
    let defined = format!("define internal void @{}", symbol::SPAWN_RELEASE_PREFIX);
    function_bodies(ir)
        .into_iter()
        .find(|body| body.contains(&defined))
        .unwrap_or_else(|| panic!("{sample} builds no release of its arguments:\n{ir}"))
}

/// A buffer the frame hands to a task is released *by the worker*: the thunk
/// that unpacks the argument block passes it to the release of what the launch
/// handed over — the frame's own release is what the transfer replaced.
#[test]
fn test_a_buffer_handed_to_a_task_is_released_by_its_worker() {
    let ir = raw_ir(HANDED_BUFFER);
    let thunk = thunk(&ir, HANDED_BUFFER);
    let released = thunk
        .lines()
        .find(|l| l.contains(&format!("call void @{}", symbol::SPAWN_RELEASE_PREFIX)))
        .unwrap_or_else(|| panic!("the worker must release what it was handed:\n{thunk}"));
    assert!(
        released.contains("thunk_arg"),
        "the release must be of the unpacked argument: {released}"
    );
    let release = handed_release(&ir, HANDED_BUFFER);
    assert!(
        release.contains("arr.free"),
        "the release must free the handed buffer:\n{release}"
    );
}
