//! IR-text guard: a function returning a view of an exception's message hands
//! its caller a fresh clone, and the caller frees it.
//!
//! The alloc-stats counter cannot hold this sample: the clone's allocation is
//! folded into the user module while its release is the runtime's
//! `axle_string_free`, so the two counters see different populations. The IR
//! carries the release decision directly, at `-O2` raw so no LLVM pass can
//! remove the call being asserted.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str =
    "tests/samples/compile_pass/exceptions/exception_message_view_return_is_released.axle";

#[test]
fn test_message_view_return_is_freed_by_its_caller() {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O2)
        .expect("the message-view sample must compile");
    let main_body: Vec<&str> = ir
        .lines()
        .skip_while(|l| !(l.starts_with("define") && l.contains("@main")))
        .take_while(|l| !l.starts_with('}'))
        .collect();
    assert!(
        main_body.iter().any(|l| l.contains("@view(")),
        "the sample must call view:\n{}",
        main_body.join("\n")
    );
    assert!(
        main_body
            .iter()
            .any(|l| l.contains("call void @axle_string_free")),
        "the caller owns the clone and must release it:\n{}",
        main_body.join("\n")
    );
}
