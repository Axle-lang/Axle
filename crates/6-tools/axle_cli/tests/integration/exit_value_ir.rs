//! IR-text guard for where a `return`'s call runs against the releases its
//! frame owes.
//!
//! A call that cannot raise stays in the `return`, after the releases, and
//! keeps the `tail` qualifier. Binding it to a temporary first would keep every
//! owned local of the frame alive across the call, and turn the call into a
//! plain one: neither shows in an exit code, so the assertion is the emitted
//! IR.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str =
    "tests/samples/compile_pass/exceptions/return_call_after_release_stays_a_tail_call.axle";

/// The lines of the function `name`, from its `define` to its closing brace.
fn body_of<'ir>(ir: &'ir str, name: &str) -> Vec<&'ir str> {
    let marker = format!("@{name}(");
    ir.lines()
        .skip_while(|line| !(line.starts_with("define ") && line.contains(&marker)))
        .take_while(|line| *line != "}")
        .collect()
}

fn position_of(lines: &[&str], needle: &str) -> Option<usize> {
    lines.iter().position(|line| line.contains(needle))
}

/// `relay` owns a `Token` and returns `step(n - 1)`: the token is released
/// ahead of the call, and the call keeps its `tail` qualifier. A hoisted call
/// would be a plain `call` bound to a temporary.
#[test]
fn test_return_of_a_call_releases_first_and_stays_a_tail_call() {
    let sample = workspace_root().join(SAMPLE);
    let ir = emit_ir_raw(&sample, OptLevel::O0).expect("the sample must compile");
    let relay = body_of(&ir, "relay");
    let release = position_of(&relay, "Token::__dtor");
    let call = position_of(&relay, "tail call fastcc i32 @step");
    assert!(
        matches!((release, call), (Some(release), Some(call)) if release < call),
        "the token is released, then the call runs as a tail call — IR:\n{}",
        relay.join("\n")
    );
}

/// `thrower` owns a `Node` and returns `refuse(1)`, which raises: the node is
/// released once, ahead of the call, so the call's unwind edge carries no
/// second release.
#[test]
fn test_return_of_a_raising_call_does_not_replay_the_release_on_its_edge() {
    let sample = workspace_root().join(SAMPLE);
    let ir = emit_ir_raw(&sample, OptLevel::O0).expect("the sample must compile");
    let thrower = body_of(&ir, "thrower");
    let releases = thrower
        .iter()
        .filter(|line| line.contains("Node::__dtor"))
        .count();
    assert_eq!(
        releases,
        1,
        "the node is released once, on the normal path only — IR:\n{}",
        thrower.join("\n")
    );
}
