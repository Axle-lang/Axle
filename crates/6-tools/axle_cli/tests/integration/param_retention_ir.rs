//! A callee that only reads its `string` argument leaves the caller's
//! release in place.
//!
//! `ffi_string_ownership` frees an owned string at the end of the scope that
//! built it — unless the value was handed to a callee that might keep it, in
//! which case the caller stands down so the two do not free it twice. That
//! question is answered per callee rather than by assuming the worst — which
//! for every method with an Axle body cost one leaked string per call.
//!
//! Neither answer is observable from a program's output: with the release the
//! string is freed, without it the string leaks, and both compute the same
//! result. Only the emitted module distinguishes them, and only inside
//! `main` — the retaining program frees the same payload too, from the
//! object's destructor, so a module-wide grep for `axle_string_free` passes
//! for both and would be reading the wrong function's cleanup.
//!
//! The two programs differ by one statement (`self.n = self.n + s.length`
//! against `self.s = v`), which is what makes the pair meaningful: an
//! analysis that cleared everything would pass the first assertion and fail
//! the second, and one that cleared nothing the reverse.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const NON_RETAINING: &str =
    "tests/samples/compile_pass/memory/string_arg_to_non_retaining_method_is_freed.axle";
const RETAINING: &str =
    "tests/samples/compile_pass/memory/string_arg_to_retaining_method_is_kept.axle";

/// The runtime release of an owned `AxleString` buffer.
const STRING_FREE: &str = "axle_string_free";

/// `main`'s function body, as the raw module prints it.
///
/// The assertion has to be scoped to one function: a destructor releasing the
/// same kind of payload lives in the same module, so counting module-wide
/// would answer a different question than the one under test.
fn main_body(ir: &str) -> String {
    let from = ir
        .find("define")
        .map(|_| ())
        .and_then(|()| {
            ir.match_indices("define").find_map(|(i, _)| {
                let line_end = ir[i..].find('\n').map(|n| i + n).unwrap_or(ir.len());
                ir[i..line_end].contains("@main").then_some(i)
            })
        })
        .expect("the emitted module must define `main`");
    let end = ir[from..].find("\n}").map(|n| from + n).unwrap_or(ir.len());
    ir[from..end].to_string()
}

/// A string handed to a method that only reads it stays the caller's, so the
/// caller releases it.
#[test]
fn param_retention_keeps_the_callers_release_for_a_reading_callee() {
    let ir = emit_ir_raw(&workspace_root().join(NON_RETAINING), OptLevel::O1)
        .expect("O1 emit for the reading callee");
    let body = main_body(&ir);

    assert!(
        body.contains(STRING_FREE),
        "the caller must keep its own release when the callee only reads the \
         argument — without it every call leaks one string:\n{body}"
    );
}

/// A string stored into the callee's field belongs to that object, so the
/// caller must stand down — a release here dangles the field.
#[test]
fn param_retention_drops_the_callers_release_for_a_storing_callee() {
    let ir = emit_ir_raw(&workspace_root().join(RETAINING), OptLevel::O1)
        .expect("O1 emit for the storing callee");
    let body = main_body(&ir);

    assert!(
        !body.contains(STRING_FREE),
        "the caller must not release a string the callee stored into a field \
         — the object frees it from its destructor, so this would be a double \
         free and a dangling field read:\n{body}"
    );
}
