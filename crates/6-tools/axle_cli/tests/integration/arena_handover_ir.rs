//! The arena context a task carries across a suspension, read off the IR.
//!
//! The arena belongs to the execution context, not to the frame: a task that
//! parks while holding arena storage must take the live arena globals with it,
//! or a sibling running on the same carrier rewinds a mark it does not own and
//! drains the parked task's finalizers. Codegen emits the four
//! `__axle_program_arena_ops_*` functions for that handover and registers them
//! with the runtime from `main`'s prologue.
//!
//! What these tests hold is *when* the mechanism is emitted — only where a task
//! and the arena meet — and *which* words it moves, because a program that
//! saves nothing and a program that saves the wrong five words both answer
//! correctly until the day two tasks park at once.
//!
//! The blob each context carries is the runtime's own block, so the
//! `--alloc-stats` tally holds the program's allocations and nothing else.
//!
//! Read raw (`emit_ir_raw`): the functions are tiny and the optimiser folds
//! their bodies into their callers before `emit_ir` sees them.

use axle_common::abi::{program_symbol, symbol};

use super::arena_matrix_support::assert_balanced_run;
use super::support::{function_body, raw_ir};

/// Two plain-`fn` tasks, each holding arena objects live across an `await`.
const TASK_AND_ARENA: &str = "tests/samples/compile_pass/concurrency/arena_across_suspend.axle";

/// A task that allocates nothing in the arena.
const TASK_ONLY: &str = "tests/samples/compile_pass/concurrency/spawn_await_basic.axle";

/// Arena storage and no launch at all.
const ARENA_ONLY: &str = "tests/samples/compile_pass/memory/arena_reset_no_leak.axle";

/// The four program-local arena entries, in registration order.
const OPS: [&str; 4] = [
    program_symbol::ARENA_OPS_BLOB_NEW,
    program_symbol::ARENA_OPS_SAVE,
    program_symbol::ARENA_OPS_LOAD,
    program_symbol::ARENA_OPS_BLOB_RELEASE,
];

/// The thread-local global each entry of the live arena context is carried in,
/// with the LLVM type it travels as. `chunk_end` is an offset into the chunk,
/// not its address: moved as a pointer it would name memory no frame owns.
const WORDS: [(&str, &str); 5] = [
    (symbol::ARENA_CURSOR, "i64"),
    (symbol::ARENA_CHUNK_BASE, "ptr"),
    (symbol::ARENA_CHUNK_END, "i64"),
    (symbol::ARENA_CHUNKS_LEN, "i64"),
    (symbol::ARENA_BIGS_LEN, "i64"),
];

/// A task that parks holding arena storage takes the context with it, and the
/// runtime learns how from `main`.
#[test]
fn test_a_task_holding_arena_storage_hands_the_context_over() {
    let ir = raw_ir(TASK_AND_ARENA);
    for entry in OPS {
        assert!(
            ir.lines()
                .any(|l| l.starts_with("define internal ") && l.contains(&format!("@{entry}("))),
            "the program must emit `{entry}`:\n{ir}"
        );
    }
    let main = function_body(&ir, "main");
    assert_eq!(
        main.lines()
            .filter(|l| {
                l.contains("call ") && l.contains(&format!("@{}(", symbol::ARENA_OPS_REGISTER))
            })
            .count(),
        1,
        "`main` must register the handover once:\n{main}"
    );
}

/// The save moves the whole live context out and the load moves it back —
/// cursor, current chunk, its end, and both open buffers. A partial save
/// silently rewinds a sibling's chunk.
#[test]
fn test_the_handover_moves_every_word_of_the_live_context() {
    let ir = raw_ir(TASK_AND_ARENA);
    let save = function_body(&ir, program_symbol::ARENA_OPS_SAVE);
    let load = function_body(&ir, program_symbol::ARENA_OPS_LOAD);
    for (global, ty) in WORDS {
        assert!(
            save.lines().any(|l| l.contains("arena.ops.save")
                && l.contains(&format!("load {ty}, ptr @{global}"))),
            "the save must read `{global}` as `{ty}`:\n{save}"
        );
        assert!(
            load.lines().any(|l| l.contains("arena.ops.load")
                && l.contains(&format!("store {ty}"))
                && l.contains(&format!("ptr @{global}"))),
            "the load must write `{global}` back as `{ty}`:\n{load}"
        );
    }
}

/// The saved words are the two pointers and the three counters, and nothing
/// else: a word moved in the wrong shape is a word restored as garbage.
#[test]
fn test_the_current_chunk_end_travels_as_an_offset_not_an_address() {
    let ir = raw_ir(TASK_AND_ARENA);
    let save = function_body(&ir, program_symbol::ARENA_OPS_SAVE);
    assert!(
        save.lines()
            .any(|l| l.contains(&format!("load ptr, ptr @{}", symbol::ARENA_CHUNK_BASE))),
        "the chunk base is an address:\n{save}"
    );
    assert!(
        save.lines()
            .any(|l| l.contains(&format!("load i64, ptr @{}", symbol::ARENA_CHUNK_END))),
        "the chunk end is an offset, not an address:\n{save}"
    );
    assert!(
        !save
            .lines()
            .any(|l| l.contains(&format!("load ptr, ptr @{}", symbol::ARENA_CHUNK_END))),
        "the chunk end was carried as a pointer:\n{save}"
    );
}

/// The conjunction is the trigger, both ways: a task that never allocates in
/// the arena pays nothing, and a program that allocates in it without ever
/// launching a task pays nothing either.
#[test]
fn test_the_handover_is_emitted_only_where_a_task_and_the_arena_meet() {
    for sample in [TASK_ONLY, ARENA_ONLY] {
        let ir = raw_ir(sample);
        for entry in OPS {
            assert!(
                !ir.contains(entry),
                "{sample} must not pay for an arena handover it never does:\n{ir}"
            );
        }
    }
}

/// A task whose buffer is arena-bumped, awaited from `main`: the main thread's
/// frame mints its blob at the switch and keeps it past the tally. The blob is
/// uncounted at both ends, so the program's own buffer is the only block the
/// tally holds.
const AWAITED_ARENA_TASK: &str = r#"
fn work(n : i64) : i32 {
    let mut buf : i8[] = new i8[n];
    buf[0] = 7 as i8;
    return buf[0] as i32;
}

fn main() : i32 {
    let r : Future<i32> = spawn work(64);
    let v : i32 = await r;
    return v - 7;
}
"#;

/// The tally balances: a blob reserved through the module `malloc` and kept for
/// the process lifetime by the thread's own frame showed as one allocation with
/// no release.
#[test]
fn test_the_context_blob_does_not_unbalance_the_allocation_tally() {
    assert_balanced_run("arena_blob_uncounted", AWAITED_ARENA_TASK);
}
