//! IR guard: a scratch `new T[n]` with a run-time count that never leaves its
//! frame is bump-allocated in the arena — declared outside any loop, under the
//! function's rewind; declared in a loop body, under that loop's per-iteration
//! rewind when its iteration keeps its arena storage. The arrays that leave the
//! frame, and those of a loop that cannot rewind, are not.
//!
//! The placement does not survive in a program's output. A scratch array served
//! by the allocator and one served by the arena fill and sum to the same number
//! and exit with the same code, so the samples beside this guard cannot tell
//! them apart; the difference is an allocator round trip per call, and the
//! rewind that reclaims the block. The guard reads the module codegen emitted.
//!
//! The control half is the non-vacuity half: an array that is returned, stored
//! in a field, handed to an `own` parameter or filled with objects would be a
//! dangling pointer or a `free` of an arena address if it were bump-allocated,
//! so each must still reach the allocator. A guard that only looked at the
//! scratch functions would pass on a compiler that stopped calling `malloc`
//! everywhere.

use axle_codegen::OptLevel;

use axle_common::abi::symbol;

use axle_codegen_lowering::labels;

use super::support::{call_needle, function_body, raw_ir_at};

/// Directory of the samples this guard reads.
const MEMORY_DIR: &str = "tests/samples/compile_pass/memory";

/// The allocator entries an arena-placed array must not reach.
const ALLOCATOR_CALLS: [&str; 5] = [
    symbol::MALLOC,
    symbol::CALLOC,
    symbol::FREE,
    symbol::HUGE_ALLOC,
    symbol::HUGE_FREE,
];

/// One function of one sample.
struct Probe {
    /// File stem of the sample under [`MEMORY_DIR`].
    sample: &'static str,
    /// The function whose allocation is under test.
    function: &'static str,
}

/// Functions whose scratch array is declared outside any loop and only the
/// frame reaches. `digits` hands its buffer to a call that returns a `string`:
/// the copy names no argument, so the call lends the buffer.
const SCRATCH: [Probe; 4] = [
    Probe {
        sample: "arena_array_function_scratch",
        function: "scratch_sum",
    },
    Probe {
        sample: "arena_array_above_the_big_threshold",
        function: "big_scratch",
    },
    Probe {
        sample: "arena_array_recursive_scratch",
        function: "depth",
    },
    Probe {
        sample: "bytes_to_string_scratch_is_lent",
        function: "digits",
    },
];

/// Functions whose array outlives the frame, one reason each: returned, stored
/// in a field, taken by an `own` parameter.
const ESCAPING_SCALAR: [Probe; 3] = [
    Probe {
        sample: "arena_array_control_returned",
        function: "returned",
    },
    Probe {
        sample: "arena_array_control_stored_in_field",
        function: "attach",
    },
    Probe {
        sample: "arena_array_control_own_param",
        function: "give_away",
    },
];

/// A function whose scratch array is declared in a loop body, and how many of
/// its loops rewind per turn.
struct LoopProbe {
    probe: Probe,
    /// The loops whose iteration keeps its arena storage, each of which takes a
    /// mark of its own every turn, beside the function's at entry.
    rewinding_loops: usize,
}

/// Functions whose scratch array is declared inside a loop that rewinds.
const LOOP_DECLARED: [LoopProbe; 4] = [
    LoopProbe {
        probe: Probe {
            sample: "arena_array_per_iteration_scratch",
            function: "hot_rounds",
        },
        rewinding_loops: 1,
    },
    LoopProbe {
        probe: Probe {
            sample: "arena_array_lending_callee",
            function: "lend_rounds",
        },
        rewinding_loops: 1,
    },
    LoopProbe {
        probe: Probe {
            sample: "arena_array_nested_loops",
            function: "nested",
        },
        rewinding_loops: 2,
    },
    LoopProbe {
        probe: Probe {
            sample: "arena_array_with_exception_in_loop",
            function: "guarded_rounds",
        },
        rewinding_loops: 1,
    },
];

/// The function whose loop-body array its body keeps to itself, in a loop an
/// object stored outside the body keeps from rewinding.
const LOOP_WITHOUT_REWIND: Probe = Probe {
    sample: "loop_arena_array_controls",
    function: "beside_a_kept_object",
};

/// The module of `probe`'s sample, as codegen emitted it.
fn ir_of(probe: &Probe) -> String {
    raw_ir_at(&format!("{MEMORY_DIR}/{}.axle", probe.sample), OptLevel::O3)
}

/// `true` when `body` calls `callee`, the `declare` of it elsewhere in the module
/// not being a site.
fn calls(body: &str, callee: &str) -> bool {
    body.lines()
        .any(|line| line.contains("call ") && line.contains(&call_needle(callee)))
}

/// `true` when `body` calls the allocator for fresh storage.
fn allocates_from_the_allocator(body: &str) -> bool {
    calls(body, symbol::MALLOC) || calls(body, symbol::CALLOC)
}

/// `true` when `body` computes any `arena.*` value.
fn uses_the_arena(body: &str) -> bool {
    body.lines()
        .any(|line| line.trim_start().starts_with("%arena."))
}

/// How many arena marks `body` packs: one per scope that rewinds.
fn arena_marks(body: &str) -> usize {
    body.lines()
        .filter(|line| {
            let line = line.trim_start();
            line.starts_with(&format!("%{}", labels::LL_ARENA_MARK_PACK)) && line.contains(" = ")
        })
        .count()
}

#[test]
fn test_arena_array_scratch_function_bumps_and_calls_no_allocator() {
    for probe in &SCRATCH {
        let ir = ir_of(probe);
        let body = function_body(&ir, probe.function);
        assert!(
            uses_the_arena(body),
            "`{}` holds a frame-bounded scratch array, which is an arena bump:\n{body}",
            probe.function
        );
        for allocator in ALLOCATOR_CALLS {
            assert!(
                !calls(body, allocator),
                "`{}` reaches `{allocator}` for a buffer its rewind already reclaims:\n{body}",
                probe.function
            );
        }
    }
}

#[test]
fn test_arena_array_scratch_function_rewinds_at_exit() {
    for probe in &SCRATCH {
        let ir = ir_of(probe);
        let body = function_body(&ir, probe.function);
        assert!(
            arena_marks(body) >= 1 && body.contains(labels::LL_ARENA_RESET_UNCHANGED),
            "`{}` bumps the arena, so it must take a mark and rewind to it:\n{body}",
            probe.function
        );
    }
}

/// A loop whose iteration keeps its arena storage rewinds at the end of every
/// turn, so the array its body declares is bumped there and the turn's mark is
/// one more than the function's. The handler of `guarded_rounds` releases the
/// caught exception, so the probes are held to no allocation, not to no release.
#[test]
fn test_arena_array_declared_in_a_rewinding_loop_bumps_and_rewinds_per_turn() {
    for looped in &LOOP_DECLARED {
        let probe = &looped.probe;
        let ir = ir_of(probe);
        let body = function_body(&ir, probe.function);
        assert!(
            uses_the_arena(body),
            "`{}` declares its array in a loop that rewinds, which is an arena bump:\n{body}",
            probe.function
        );
        assert!(
            !allocates_from_the_allocator(body),
            "`{}` reaches the allocator for an array its turn's rewind reclaims:\n{body}",
            probe.function
        );
        let scopes = 1 + looped.rewinding_loops;
        assert!(
            arena_marks(body) >= scopes,
            "`{}` must take a mark at entry and one per turn of each rewinding loop, \
             {scopes} in all:\n{body}",
            probe.function
        );
    }
}

/// The control: a loop that cannot rewind would pile up one bump per turn until
/// the function returns, so its array keeps the allocator and is freed each
/// turn, and the loop takes no mark of its own.
#[test]
fn test_arena_array_declared_in_a_loop_that_cannot_rewind_stays_on_the_allocator() {
    let ir = ir_of(&LOOP_WITHOUT_REWIND);
    let body = function_body(&ir, LOOP_WITHOUT_REWIND.function);
    assert!(
        allocates_from_the_allocator(body),
        "the array of a loop that cannot rewind stays on the allocator:\n{body}"
    );
    assert!(
        calls(body, symbol::FREE) || calls(body, symbol::HUGE_FREE),
        "the array of a loop that cannot rewind is freed every turn:\n{body}"
    );
    assert!(
        arena_marks(body) <= 1,
        "only the function's own bumps may take a mark here:\n{body}"
    );
}

#[test]
fn test_arena_array_returned_beside_scratch_splits_the_two_lifetimes() {
    let probe = Probe {
        sample: "arena_array_returned_beside_scratch",
        function: "build",
    };
    let ir = ir_of(&probe);
    let body = function_body(&ir, probe.function);
    assert!(
        uses_the_arena(body),
        "the scratch `tmp` never leaves `build`, so it is an arena bump:\n{body}"
    );
    assert!(
        allocates_from_the_allocator(body),
        "the returned `out` outlives `build`, so it stays on the allocator:\n{body}"
    );
    assert!(
        !calls(body, symbol::FREE) && !calls(body, symbol::HUGE_FREE),
        "`build` releases nothing: the caller owns `out`, the rewind owns `tmp`:\n{body}"
    );
}

#[test]
fn test_arena_array_escaping_scalar_array_stays_on_the_allocator() {
    for probe in &ESCAPING_SCALAR {
        let ir = ir_of(probe);
        let body = function_body(&ir, probe.function);
        assert!(
            allocates_from_the_allocator(body),
            "`{}` hands its array to a name that outlives the frame, so it stays on \
             the allocator:\n{body}",
            probe.function
        );
        assert!(
            !uses_the_arena(body),
            "`{}` must not place an escaping array in the arena:\n{body}",
            probe.function
        );
    }
}

#[test]
fn test_arena_array_of_objects_stays_on_the_allocator() {
    let probe = Probe {
        sample: "arena_array_control_object_elements",
        function: "item_sum",
    };
    let ir = ir_of(&probe);
    let body = function_body(&ir, probe.function);
    assert!(
        allocates_from_the_allocator(body),
        "an array of objects owes a release per slot, so it stays on the allocator:\n{body}"
    );
}

#[test]
fn test_arena_array_constant_size_buffer_passed_to_a_lender_stays_in_the_frame() {
    let probe = Probe {
        sample: "arena_array_lending_callee",
        function: "lend_constant",
    };
    let ir = ir_of(&probe);
    let body = function_body(&ir, probe.function);
    assert!(
        body.lines().any(|line| {
            line.contains(labels::LL_FRAME_ARRAY_REGION) && line.contains(" = alloca ")
        }),
        "a constant-size buffer is a frame slot even when a lending callee reads it:\n{body}"
    );
    assert!(
        !uses_the_arena(body),
        "the stack is preferred whenever the size is constant:\n{body}"
    );
    for allocator in ALLOCATOR_CALLS {
        assert!(
            !calls(body, allocator),
            "`lend_constant` reaches `{allocator}` for a buffer the frame holds:\n{body}"
        );
    }
}
