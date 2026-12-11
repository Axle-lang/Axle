//! IR-text guard for the release a `catch` handler owes the object it bound
//! when it exits abruptly.
//!
//! A `catch (e)` binding is the thrown object's one owner, and the handler used
//! to release it on its fall-through edge alone. A `return` out of the handler
//! body — `return e.message.length;` being the common shape — and a *fresh*
//! `throw` out of it each abandon the `libc` allocation with no owner. The
//! release is invisible to every other guard: the sample answers `0` whether or
//! not it happens, and the object's free runs inside the runtime staticlib, past
//! the `--alloc-stats` redirect, so neither an exit code nor a counted balance
//! reads it (the two integration suites that read the counter state the same
//! blindness). The assertion is therefore the emitted IR.

use axle_common::abi::symbol;

use axle_codegen::OptLevel;

use super::support::{call_needle, emit_ir_raw, workspace_root};

/// A function that `return`s from inside its `catch`, called in a loop.
const RETURNING: &str =
    "tests/samples/compile_pass/control_flow/try_catch_return_in_loop_releases_exception.axle";

/// A `catch` that `throw`s a fresh exception, caught by an enclosing `try`.
const FRESH_THROW: &str =
    "tests/samples/compile_pass/control_flow/catch_fresh_throw_releases_caught_object.axle";

/// Call sites of `axle_exception_free` whose argument is reloaded from the
/// catch-binding storage (`try.value…`). The module's `declare` line and the
/// throw-site and native-throw releases do not qualify.
fn catch_binding_releases(ir: &str) -> usize {
    let needle = call_needle(symbol::EXCEPTION_FREE);
    ir.lines()
        .map(str::trim)
        .filter(|l| l.starts_with("call ") && l.contains(&needle) && l.contains("try.value"))
        .count()
}

/// A `return` out of a catch body releases the object the binding owns.
///
/// The handler returns, so the block is already terminated when the
/// normal-completion free would run; the release must ride the `return` edge
/// instead. Without the fix the module carries no such call at all.
#[test]
fn test_return_from_a_catch_body_releases_the_caught_object() {
    let path = workspace_root().join(RETURNING);
    let ir = emit_ir_raw(&path, OptLevel::O0).expect("the sample must compile");
    assert_eq!(
        catch_binding_releases(&ir),
        1,
        "the handler returns, so its caught object is released on that edge \
         exactly once — without the fix the module carries no such call — IR:\n{ir}"
    );
}

/// A fresh `throw` out of a catch body releases the object the binding owns.
///
/// `e`'s object is not the one rethrown (the fresh `B` is), so it dies with the
/// frame and must be released at the throw edge; `f`'s own binding is released
/// at its `return`. Two catch-binding releases in the module — one without the
/// fix, when `e` leaks. A rethrow is deliberately not the sample: `throw e`
/// makes the binding escape, so no owner is pushed and no release is owed.
#[test]
fn test_fresh_throw_from_a_catch_body_releases_the_caught_object() {
    let path = workspace_root().join(FRESH_THROW);
    let ir = emit_ir_raw(&path, OptLevel::O0).expect("the sample must compile");
    assert_eq!(
        catch_binding_releases(&ir),
        2,
        "the caught `e` is released at the fresh `throw` and the enclosing `f` at \
         its `return` — one means the throw released nothing — IR:\n{ir}"
    );
}
