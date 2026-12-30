//! A body opened at a call site keeps the float mode it was written under.
//!
//! The exit code cannot tell a contracted product from a strict one on a machine
//! that fuses nothing, so the raw `-O1` module is read: it shows what sema opened,
//! before LLVM's own inliner, which moves each instruction with its flags.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/a_float_mode_survives_inlining.axle";

/// The body of the function named `name`.
fn body_of(ir: &str, name: &str) -> String {
    let symbol = format!("@{name}(");
    let body: Vec<&str> = ir
        .lines()
        .skip_while(|line| !(line.starts_with("define") && line.contains(&symbol)))
        .take_while(|line| *line != "}")
        .collect();
    assert!(!body.is_empty(), "the module defines no `{name}`");
    body.join("\n")
}

#[test]
fn test_strict_callee_stays_a_call_in_a_caller_of_another_mode() {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O1).expect("raw emit");
    for caller in ["strict_from_default", "strict_from_fast"] {
        let body = body_of(&ir, caller);
        assert!(!body.contains("fmul"), "`{caller}` opened it:\n{body}");
        assert!(body.contains("@strict_axpy("), "no call left:\n{body}");
    }
    let callee = body_of(&ir, "strict_axpy");
    assert!(callee.contains("fmul double"), "strict product:\n{callee}");
}

/// A constructor is opened by its own pass, which asks the same question.
#[test]
fn test_constructor_stays_a_call_in_a_caller_of_another_mode() {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O1).expect("raw emit");
    let body = body_of(&ir, "built_from_strict");
    assert!(
        !body.contains("fmul"),
        "the constructor was opened:\n{body}"
    );
}

/// The half that keeps the first one honest: with one mode on both sides, the
/// body is still opened.
#[test]
fn test_callee_of_the_same_mode_is_still_opened() {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O1).expect("raw emit");
    let strict = body_of(&ir, "strict_from_strict");
    assert!(strict.contains("fmul double"), "not opened:\n{strict}");
    let default = body_of(&ir, "default_from_default");
    assert!(
        default.contains("fmul contract double"),
        "not opened:\n{default}"
    );
}
