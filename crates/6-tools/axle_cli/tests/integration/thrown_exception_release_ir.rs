//! IR-text guard for who releases the object a `throw` hands to the runtime.
//!
//! A throw of a stdlib exception class leaves the frame through
//! `axle_native_throw(name, message)`: the runtime is handed the text and no
//! pointer, and the `catch` downstream binds the runtime's own per-thread
//! placeholder. So the instance has no owner after the throw, and the throw
//! site is the last place it can be released — which no exit code and no
//! allocation tally shows (the release runs `libc::free` inside the runtime,
//! past the counter's redirect).
//!
//! The two numbers are the assertion. The sample throws five times and three
//! of those objects are the frame's, so a release that stopped being emitted
//! and one emitted for an object another owner still releases are each a
//! different failure — the second being the double free.

use axle_common::abi::symbol;

use axle_codegen::OptLevel;

use super::support::{call_needle, emit_ir_raw, workspace_root};

const SAMPLE: &str =
    "tests/samples/compile_pass/memory/thrown_exception_owned_here_is_released.axle";

/// How many throws leave the frame through the runtime's name→id registry.
fn native_throws(ir: &str) -> usize {
    let needle = call_needle(symbol::NATIVE_THROW);
    calls_to(ir, &needle).count()
}

/// Releases of an object the frame owned — every other `axle_exception_free`
/// frees what `axle_take_exception` handed a `catch` back.
fn releases_of_an_owned_object(ir: &str) -> usize {
    let needle = call_needle(symbol::EXCEPTION_FREE);
    calls_to(ir, &needle)
        .filter(|l| !l.contains("take_exception") && !l.contains("try.value"))
        .count()
}

/// The call sites of `callee`, which the module's `declare` line is not.
fn calls_to<'a>(ir: &'a str, callee: &'a str) -> impl Iterator<Item = &'a str> {
    ir.lines()
        .map(str::trim)
        .filter(move |l| l.starts_with("call ") && l.contains(callee))
}

#[test]
fn test_throw_releases_the_object_the_frame_owned_and_not_the_callers() {
    let path = workspace_root().join(SAMPLE);
    let ir = emit_ir_raw(&path, OptLevel::O0).expect("the sample must compile");
    assert_eq!(
        native_throws(&ir),
        5,
        "the sample throws five times — IR:\n{ir}"
    );
    assert_eq!(
        releases_of_an_owned_object(&ir),
        3,
        "the object built at the throw, the one handed over and the one bound \
         are the frame's; the borrowed parameter is the caller's and the field \
         read is the container's — IR:\n{ir}"
    );
}
