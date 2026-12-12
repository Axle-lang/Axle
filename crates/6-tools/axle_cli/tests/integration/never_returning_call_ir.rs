//! IR-text guard: a call to a runtime entry point that never returns is the
//! last instruction of its block.
//!
//! The stamp sema writes on the call is what codegen reads to seal the block with
//! `unreachable`; without it the guard clause's `if` body would branch to the
//! join like an ordinary one, and the dead path would carry whatever the
//! surrounding lowerer emits after a call. The exit code of the sample cannot
//! show it — the process leaves either way — so the assertion is the emitted IR.
//!
//! Read on the **raw** module at `-O0`: the optimiser would delete the dead
//! successor of a `noreturn` call by itself and the guard would pass on a
//! compiler that sealed nothing.

use axle_common::abi::symbol;

use axle_codegen::OptLevel;

use super::support::{call_needle, emit_ir_raw, function_body, workspace_root};

/// A guard clause ending in `exit(2)`, taken at run time.
const GUARD_CLAUSE: &str =
    "tests/samples/compile_pass/control_flow/exit_taken_in_guard_clause.axle";

/// The instruction that follows the first call to `symbol` in `body`, blank
/// lines aside.
fn instruction_after_call<'a>(body: &'a str, symbol: &str) -> Option<&'a str> {
    let needle = call_needle(symbol);
    let mut lines = body.lines().map(str::trim);
    lines.find(|line| line.contains("call ") && line.contains(&needle))?;
    lines.find(|line| !line.is_empty())
}

#[test]
fn test_never_returning_call_is_followed_by_unreachable_in_the_guard_clause() {
    let path = workspace_root().join(GUARD_CLAUSE);
    let ir = emit_ir_raw(&path, OptLevel::O0).expect("the sample must compile");
    let body = function_body(&ir, "unwrap");
    assert_eq!(
        instruction_after_call(body, symbol::EXIT),
        Some("unreachable"),
        "the call to exit ends its block — IR:\n{body}"
    );
}

/// The control half: a guard clause ending in a call that returns is followed by
/// the branch to the join, so the assertion above reads the stamp and not the
/// shape of every call.
#[test]
fn test_returning_call_is_not_followed_by_unreachable() {
    let path = workspace_root().join(GUARD_CLAUSE);
    let ir = emit_ir_raw(&path, OptLevel::O0).expect("the sample must compile");
    let body = function_body(&ir, "main");
    let after = instruction_after_call(body, "unwrap");
    assert_ne!(after, Some("unreachable"), "unwrap returns — IR:\n{body}");
}
