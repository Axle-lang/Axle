//! Which allocator entry and which deallocator a site reaches, read off the
//! module codegen emitted.
//!
//! The allocation family's decisions do not survive in a program's output. A
//! dynamic `T[]` released through `libc::free` instead of the tier dispatcher,
//! or an arena allocation routed through the whole-pool bulk entry instead of
//! the inlined bump, both hand back the same bytes and exit with the same code
//! as the correct shape on every input a sample can carry — the fault is
//! visible only once a buffer large enough to have been mmap'd reaches a `free`
//! that has never seen it, which is the machine and not the program. Nothing
//! there is observable, so the guard has to read the emitted IR.
//!
//! Read with [`emit_ir_raw`](super::support::emit_ir_raw): the property is what
//! codegen produced, and the `-O1` pipeline's own inlining would fold the very
//! call sites these tests count into their callers.

use axle_common::abi::symbol;

use axle_codegen::OptLevel;

use super::support::{call_needle, function_body, ir_at, raw_ir_at};

/// A call-free arena allocation loop: escape analysis cannot sink the object to
/// the frame, so the arena bump is emitted rather than reused.
const ARENA_LOOP: &str = "tests/samples/compile_pass/memory/arena_loop_reads_no_thread_local.axle";

/// A dynamic `i64[]` bound twice from literal counts and abandoned at scope
/// exit — the plain dynamic-array teardown, with no per-element cleanup to
/// confuse the trailing release and no single initialiser to name its tier.
const DYNAMIC_ARRAY: &str =
    "tests/samples/compile_pass/optimize/dynamic_array_rebound_released_through_dispatcher.axle";

/// A dynamic `i64[]` allocated once from a literal count: its tier is its
/// initialiser's.
const CONSTANT_COUNT_ARRAY: &str =
    "tests/samples/compile_pass/optimize/dynamic_array_free_needs_no_overflow_guard.axle";

/// A constant-count buffer handed to a callee, so it is named beyond indexing.
const BUFFER_HANDED_ON: &str =
    "tests/samples/compile_pass/optimize/constant_count_buffer_handed_to_a_callee_keeps_dispatcher.axle";

/// A constant-count buffer written and read back inside one inlined helper.
const UNOBSERVED_BUFFER: &str =
    "tests/samples/compile_pass/optimize/constant_count_buffer_leaves_no_allocation.axle";

/// The arena's allocation and scope rewind are inlined bump / bit-twiddling
/// instructions, never the bulk runtime entries.
///
/// `axle_arena_allocate` (the pre-inline per-chunk entry) and the whole-pool
/// `axle_arena_reset` both exist in the runtime and both allocate / release
/// correctly, so routing a site through either answers identically — the
/// difference is only that the fast path left the FFI boundary, which is the
/// whole reason the inlined mechanism exists. The slow path (`axle_arena_alloc_slow`)
/// must still be present: it is the cold branch a full chunk takes, and its
/// absence would mean the fast path is emitted with no way to grow.
///
/// Reddens if codegen routes an `ArenaAlloc` through the bulk `axle_arena_allocate`
/// or the function rewind through `axle_arena_reset`: both would put the symbol
/// in the module. The `ARENA_RESET` needle carries its `(` so it does not match
/// the emitted per-mark rewind `axle_arena_reset_to_mark`, a different symbol.
#[test]
fn test_arena_allocation_is_an_inlined_bump_never_the_bulk_entries() {
    let ir = raw_ir_at(ARENA_LOOP, OptLevel::O0);

    assert!(
        ir.contains(&call_needle(symbol::ARENA_ALLOC_SLOW)),
        "the sample must reach the arena, or the absences below measure \
         nothing — the slow path is the cold branch the inlined bump takes:\n{ir}"
    );
    assert!(
        !ir.contains(&call_needle(symbol::ARENA_ALLOCATE)),
        "an arena allocation is an inlined bump, not a call to the bulk entry \
         `{}` — routing it through the runtime would still allocate, and would \
         lose the fast path silently:\n{ir}",
        symbol::ARENA_ALLOCATE
    );
    assert!(
        !ir.contains(&call_needle(symbol::ARENA_RESET)),
        "a scope rewind is `{}`, releasing only down to the mark — the \
         whole-pool `{}` would recycle every chunk, including a caller's:\n{ir}",
        symbol::ARENA_RESET_TO_MARK,
        symbol::ARENA_RESET
    );
}

/// A dynamic `T[]` whose allocator is not its initialiser's is released through
/// the tier dispatcher, never the raw libc entry.
///
/// Such a `T[]` slot's allocator is known only at runtime — it may hold a libc or
/// an mmap'd huge buffer depending on the size last stored — so the teardown hands
/// the buffer to `__axle_runtime_huge_free`, which `munmap`s a recorded mapping
/// and `libc::free`s a small one. Handing the same pointer to `free` directly
/// answers correctly for every buffer the libc allocated and is undefined for
/// the ones it did not, so the program passes until a large array is grown and
/// dropped.
///
/// Reddens if `free_dynamic_array_buffer` stops using the dispatcher and emits
/// `emit_buffer_free(cg, base, None)` — the dispatcher call leaves `main` and a
/// `@free(` appears in its place. `main` is read whole, and the `malloc`/`calloc`
/// assertion keeps it from being empty of the allocation under test.
#[test]
fn test_dynamic_array_buffer_is_released_through_the_tier_dispatcher() {
    let ir = raw_ir_at(DYNAMIC_ARRAY, OptLevel::O1);
    let main = function_body(&ir, "main");

    assert!(
        main.contains(&call_needle(symbol::MALLOC)) || main.contains(&call_needle(symbol::CALLOC)),
        "the sample must allocate the buffer in `main`, or the release below \
         measures nothing:\n{main}"
    );
    assert!(
        main.contains(&call_needle(symbol::HUGE_FREE)),
        "a dynamic `T[]` is released through `{}`, which routes by its own \
         mapping record — a `T[]` may hold an mmap'd buffer `free` \
         cannot release:\n{main}",
        symbol::HUGE_FREE
    );
    assert!(
        !main
            .lines()
            .any(|l| l.contains("call ") && l.contains(&call_needle(symbol::FREE))),
        "the buffer must not reach the raw `{}` — the tier is a runtime fact, \
         so only the dispatcher that reads the header can pick the right \
         deallocator:\n{main}",
        symbol::FREE
    );
}

/// A constant-count `new T[k]` local is released by the libc `free` its
/// `malloc` pairs with, never the dispatcher.
///
/// The sample declares the buffer inside a loop that also stores an object
/// outside the turn, so the loop takes no per-turn rewind: a buffer outside any
/// loop, or one the turn's rewind reclaims, is bump-allocated and has no
/// `malloc` to pair.
///
/// The count is a literal below the huge threshold, so the buffer can only have
/// come from libc: the dispatcher's runtime lookup would answer what the type of
/// the initialiser already says, and its opaque body is what keeps LLVM from
/// pairing the call with the `malloc`.
///
/// Reddens if the release of the sample's local goes back through
/// `__axle_runtime_huge_free`. The `malloc` assertion keeps the body from being
/// empty of the allocation under test, and the rebound sample above is the half
/// that keeps the dispatcher assertion from passing on a compiler that never
/// emits it.
#[test]
fn test_constant_count_buffer_is_released_by_the_libc_free_its_malloc_pairs_with() {
    let ir = raw_ir_at(CONSTANT_COUNT_ARRAY, OptLevel::O1);
    let main = function_body(&ir, "main");

    assert!(
        main.contains(&call_needle(symbol::MALLOC)),
        "the sample must allocate the buffer in `main`, or the release below          measures nothing:
{main}"
    );
    assert!(
        main.lines()
            .any(|l| l.contains("call ") && l.contains(&call_needle(symbol::FREE))),
        "a constant-count buffer is freed by `{}`, the deallocator of the          `malloc` that made it:
{main}",
        symbol::FREE
    );
    assert!(
        !main.contains(&call_needle(symbol::HUGE_FREE)),
        "the dispatcher `{}` is opaque to LLVM, so a buffer released through it          keeps its `malloc`:
{main}",
        symbol::HUGE_FREE
    );
}

/// A constant-count buffer nothing observes leaves no allocation in the
/// optimised module.
///
/// The end the release shape serves: with `free` paired to `malloc`, LLVM removes
/// both, the header stores and the element stores. Through the dispatcher the
/// same function kept all of them and returned a constant.
///
/// Reddens if the buffer's release stops being the pairing `free`.
#[test]
fn test_unobserved_constant_count_buffer_is_removed_at_o2() {
    let ir = ir_at(UNOBSERVED_BUFFER, OptLevel::O2);
    let main = function_body(&ir, "main");

    for callee in [symbol::MALLOC, symbol::FREE, symbol::HUGE_FREE] {
        assert!(
            !main.contains(&call_needle(callee)),
            "an unobserved buffer must not survive as a call to `{callee}`:
{main}"
        );
    }
}

/// A constant-count buffer named beyond indexing keeps the dispatcher.
///
/// Handed to a callee, the buffer may be reached by a name that outlives the
/// scope owning it; a libc `free` that LLVM can see would make a read through
/// that name undefined behaviour, where the opaque dispatcher leaves it a plain
/// read of released memory the owner's release already settled.
///
/// The sample declares the buffer inside a loop that also stores an object
/// outside the turn: the loop takes no per-turn rewind, so the buffer is not
/// bump-allocated and still reaches libc.
///
/// Reddens if the confinement test is dropped and the buffer is released by the
/// pairing `free` whatever else names it.
#[test]
fn test_constant_count_buffer_named_beyond_indexing_keeps_the_dispatcher() {
    let ir = raw_ir_at(BUFFER_HANDED_ON, OptLevel::O1);
    let main = function_body(&ir, "main");

    assert!(
        main.contains(&call_needle(symbol::HUGE_FREE)),
        "a buffer handed to a callee is released through `{}`:
{main}",
        symbol::HUGE_FREE
    );
    assert!(
        !main
            .lines()
            .any(|l| l.contains("call ") && l.contains(&call_needle(symbol::FREE))),
        "only a purely indexed buffer may reach the raw `{}`:
{main}",
        symbol::FREE
    );
}
