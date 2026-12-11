//! IR guards for the arena family's emission: the mark a scope packs, the rewind
//! it takes at every exit, and the finalizer bracket a scope that owns a
//! destructor carries.
//!
//! All three are inlined bit-twiddling and runtime calls whose correctness the
//! nominal exit code does not observe. A mark packed with the wrong shift or mask
//! still runs; the runtime then unpacks a garbage position on the cold branch and
//! rewinds to a cursor that is not the one the scope inherited — a use-after-free
//! of a live arena object, or a leak, in the case where a chunk swapped. A rewind
//! that dropped its bare-store fast path still answers right while paying an FFI
//! call per scope exit. A finalizer bracket omitted over an object that owns a
//! destructor skips a `drop()` that the sample's exit code cannot see unless the
//! destructor prints.
//!
//! Read raw (`emit_ir_raw`), the module as codegen emitted it, and one function at
//! a time (`function_body`): the four arena operations are tiny functions the
//! `-O1` pipeline folds into their callers, and a symbol found anywhere in the
//! module may be the shared `declare`.
//!
//! The per-iteration loop scope — the second mark/rewind pair a loop body
//! qualifying for it carries — is deliberately not locked here. A sample shaped
//! for it stack-promotes its loop objects, so no function carries the in-loop
//! mark to assert against; the corpus holds no program whose IR shows one. A
//! guard whose signal the corpus cannot produce cannot redden — decoration, not
//! a lock — so the mechanism is held by the runtime's own rewind tests instead.
//!
//! Bounds-check elision is the other half of this perimeter and is already locked
//! by the sibling guards that pair a covered program with an uncovered control
//! (`bounds_redundancy_ir`, `relational_bound_ir`, `interproc_fault_ir`); this
//! file carries the arena half, whose emission none of them reads.

use axle_codegen::OptLevel;

use axle_common::abi::symbol;
use axle_common::limits;

use axle_codegen_lowering::labels;

use super::support::{block_named, function_body, raw_ir_at};

/// A loop whose arena objects carry a user `drop()`: the finalizer bracket.
const DESTRUCTOR_SCOPE: &str = "tests/samples/compile_pass/memory/arena_runs_user_destructor.axle";

/// An arena loop whose objects own nothing: no finalizer bracket.
const PLAIN_SCOPE: &str = "tests/samples/compile_pass/memory/arena_loop_reads_no_thread_local.axle";

/// The mark packs `chunks << 48 | bigs << 32 | cursor & 0xFFFFFFFF`, the exact
/// layout the runtime's `reset_to_mark` unpacks.
///
/// A shift or the mask drifting from the shared constant makes the packed mark
/// name a position no allocation ever reached; the cold reset then rewinds past
/// live objects. The three constants are read from `axle_common::limits`, the
/// source the emitter reads too, so this pins the *emitted literal* against them.
#[test]
fn test_the_arena_mark_packs_the_counts_and_the_cursor_with_the_shared_shifts() {
    let ir = raw_ir_at(DESTRUCTOR_SCOPE, OptLevel::O0);
    let run = function_body(&ir, "run");
    assert!(
        run.contains(labels::LL_ARENA_MARK_PACK),
        "the sample must emit an arena mark:\n{run}"
    );
    let chunks_shift = format!(", {}", limits::ARENA_MARK_CHUNKS_SHIFT);
    let bigs_shift = format!(", {}", limits::ARENA_MARK_BIGS_SHIFT);
    let cursor_mask = limits::ARENA_MARK_CURSOR_MASK.to_string();
    assert!(
        run.lines()
            .any(|l| l.trim_start().contains("shl i64") && l.trim_end().ends_with(&chunks_shift)),
        "the chunk count must be shifted to bit 48 (want `{}`):\n{run}",
        limits::ARENA_MARK_CHUNKS_SHIFT
    );
    assert!(
        run.lines()
            .any(|l| l.trim_start().contains("shl i64") && l.trim_end().ends_with(&bigs_shift)),
        "the big-alloc count must be shifted to bit 32 (want `{}`):\n{run}",
        limits::ARENA_MARK_BIGS_SHIFT
    );
    assert!(
        run.lines()
            .any(|l| l.trim_start().contains("and i64") && l.contains(&cursor_mask)),
        "the cursor must be masked to its 32-bit field (`{cursor_mask}`):\n{run}"
    );
}

/// The common rewind is a bare `store` to the cursor global, and only a chunk or
/// big count that moved drops to `axle_arena_reset_to_mark`.
///
/// Dropping the fast path keeps the program correct but pays an FFI call per
/// scope exit; dropping the slow path leaks every chunk a scope swapped. Both
/// blocks are asserted, so neither half can be removed silently.
#[test]
fn test_the_arena_rewind_takes_the_bare_store_until_a_count_moves() {
    let ir = raw_ir_at(DESTRUCTOR_SCOPE, OptLevel::O0);
    let run = function_body(&ir, "run");

    let fast = block_named(run, labels::LL_ARENA_RESET_FAST_BB);
    assert!(
        fast.contains(&format!("ptr @{}", symbol::ARENA_CURSOR)),
        "the common rewind must be a bare store to the cursor global:\n{fast}"
    );
    assert!(
        !fast.contains(&format!("@{}(", symbol::ARENA_RESET_TO_MARK)),
        "the common rewind must not call into the runtime:\n{fast}"
    );

    let slow = block_named(run, labels::LL_ARENA_RESET_SLOW_BB);
    assert!(
        slow.contains(&format!("@{}(", symbol::ARENA_RESET_TO_MARK)),
        "a chunk/big count that moved must rewind through the runtime:\n{slow}"
    );

    assert!(
        run.contains(labels::LL_ARENA_RESET_UNCHANGED),
        "the reset must branch on whether the live counts still agree with the \
         mark, or the fast path rewinds a chunk table the runtime already moved:\n{run}"
    );
}

/// A scope whose objects own a destructor captures a watermark, registers each
/// object's teardown, and runs them back before the rewind.
///
/// The order is the invariant: a registered object lives in a chunk the rewind
/// recycles, so running its destructor afterwards hands it storage already on the
/// freelist. An omitted bracket skips the `drop()` entirely.
#[test]
fn test_an_arena_scope_owning_a_destructor_brackets_its_registrations() {
    let ir = raw_ir_at(DESTRUCTOR_SCOPE, OptLevel::O0);
    let run = function_body(&ir, "run");
    assert!(
        run.contains(&format!("call i64 @{}(", symbol::ARENA_FINALIZERS_LEN)),
        "the scope must capture the finalizer watermark at its entry:\n{run}"
    );
    assert!(
        run.contains(&format!("call void @{}(", symbol::ARENA_PUSH_FINALIZER)),
        "an arena-resident object owning a destructor must register it:\n{run}"
    );
    assert!(
        run.contains(&format!("call void @{}(", symbol::ARENA_RUN_FINALIZERS_TO)),
        "the scope must run its registrations before the rewind:\n{run}"
    );
}

/// The bracket is paid for only where something owns a destructor: an arena scope
/// of plain data emits none of the three calls.
///
/// Non-vacuity rides on the same function still taking a mark — it *is* an arena
/// scope, so an absence here is the flag, not a missing allocation.
#[test]
fn test_an_arena_scope_owning_nothing_registers_nothing() {
    let ir = raw_ir_at(PLAIN_SCOPE, OptLevel::O0);
    let run = function_body(&ir, "run");
    assert!(
        run.contains(labels::LL_ARENA_MARK_PACK),
        "the control must still allocate in the arena, or its absence proves nothing:\n{run}"
    );
    for sym in [
        symbol::ARENA_FINALIZERS_LEN,
        symbol::ARENA_PUSH_FINALIZER,
        symbol::ARENA_RUN_FINALIZERS_TO,
    ] {
        assert!(
            !run.contains(sym),
            "a scope whose objects carry no destructor must not pay for the \
             finalizer list, but `{sym}` appears in:\n{run}"
        );
    }
}
