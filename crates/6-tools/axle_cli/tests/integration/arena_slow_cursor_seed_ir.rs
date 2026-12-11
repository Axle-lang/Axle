//! IR-text guard for what the arena's slow path is handed as its cursor.
//!
//! `axle_arena_alloc_slow` takes the cursor as an **in-out** parameter and has
//! two early returns — a zero-sized request and one larger than a chunk — that
//! hand back a pointer without writing it, because there is no cursor to move.
//! The caller commits whatever the slot holds afterwards. So a slot that
//! arrives unwritten commits stack garbage as the arena cursor, and every later
//! allocation in that arena computes its offset from it.
//!
//! Neither early return is reachable from an Axle program — every arena
//! allocation is an object of a class whose size is neither zero nor past a
//! chunk — which is exactly why this reads the IR instead of an exit code. The
//! contract is the runtime's, the obligation is the caller's, and nothing about
//! the running program shows whether it is met.

use axle_common::abi::symbol;

use axle_codegen::OptLevel;

use super::support::{call_needle, emit_ir_raw, workspace_root};

/// A loop whose allocation must outlive its iteration, so escape analysis
/// cannot sink it to the frame and the arena bump is emitted.
const SAMPLE: &str = "tests/samples/compile_pass/memory/arena_loop_reads_no_thread_local.axle";

/// The slot codegen hands to `axle_arena_alloc_slow` as `out_cursor`, read out
/// of the call itself rather than assumed from the label — the argument
/// position is what the runtime's contract is written against.
fn out_cursor_operand(ir: &str) -> String {
    let needle = call_needle(symbol::ARENA_ALLOC_SLOW);
    let call = ir
        .lines()
        .map(str::trim)
        .find(|l| l.contains(&needle))
        .unwrap_or_else(|| panic!("the sample must emit the arena slow path — IR:\n{ir}"));
    let args = call
        .split_once(needle.as_str())
        .and_then(|(_, rest)| rest.split_once(')'))
        .map(|(args, _)| args)
        .unwrap_or_else(|| panic!("malformed call line: {call}"));
    // `(i64 <size>, ptr <out_cursor>, ptr <out_base>, …)` — the second.
    let second = args
        .split(',')
        .nth(1)
        .unwrap_or_else(|| panic!("the slow path takes six arguments: {call}"));
    second
        .split_whitespace()
        .next_back()
        .unwrap_or_else(|| panic!("no operand in {second:?}"))
        .to_string()
}

#[test]
fn test_arena_slow_path_is_handed_a_cursor_it_can_return_unchanged() {
    let path = workspace_root().join(SAMPLE);
    let ir = emit_ir_raw(&path, OptLevel::O0).expect("the arena sample must compile");
    let slot = out_cursor_operand(&ir);

    // The slot is a frame slot, not the thread-local itself: the whole point of
    // the scratch is that the runtime may write it without the inlined fast
    // path having to reload the global. If that ever changes, the seeding
    // question below changes with it and this test must be re-read.
    assert!(
        ir.contains(&format!("{slot} = alloca i64")),
        "the out-cursor operand {slot} must be a frame slot — IR:\n{ir}"
    );

    // Everything the slow block does, in order, up to the call.
    let needle = call_needle(symbol::ARENA_ALLOC_SLOW);
    let before_call: Vec<&str> = ir
        .lines()
        .map(str::trim)
        .take_while(|l| !l.contains(&needle))
        .collect();

    let seeded = before_call
        .iter()
        .any(|l| l.starts_with("store i64 ") && l.contains(&format!("ptr {slot},")));
    assert!(
        seeded,
        "nothing writes {slot} before the call, so an early return leaves the \
         caller committing an uninitialised slot as the arena cursor — IR:\n{ir}"
    );

    // And what it is seeded *with* is a cursor, not a constant: seeding with
    // zero would satisfy the assertion above and reset the arena to its first
    // byte on every big allocation.
    let seed = before_call
        .iter()
        .rev()
        .find(|l| l.starts_with("store i64 ") && l.contains(&format!("ptr {slot},")))
        .and_then(|l| l.strip_prefix("store i64 "))
        .and_then(|rest| rest.split(',').next())
        .expect("the seeding store has an operand")
        .trim()
        .to_string();
    assert!(
        seed.starts_with('%'),
        "{slot} is seeded with the literal {seed}; the live cursor is what the \
         runtime may hand straight back — IR:\n{ir}"
    );
    assert!(
        before_call
            .iter()
            .any(|l| l.starts_with(&format!("{seed} = load i64"))),
        "{seed} is not loaded in this block, so what seeds {slot} is not the \
         cursor as it stands at the call — IR:\n{ir}"
    );
}
