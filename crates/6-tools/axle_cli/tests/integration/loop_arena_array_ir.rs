//! IR guard: a scratch `new T[n]` declared in a loop body, reached only by its
//! own name, in a loop whose iteration keeps its arena storage to itself, is
//! bumped in the arena and reclaimed by that loop's per-iteration rewind; the
//! loop-body buffers that outlive their turn, or sit in a loop that cannot
//! rewind, keep the allocator.
//!
//! The samples check their own values and are held to allocation balance, but
//! neither tells the arena from the heap: both answer the same number. The
//! difference is an allocator round trip per turn, and a mark and a rewind per
//! turn instead, so the guard reads the module codegen emitted.
//!
//! The mark is what says *per iteration*: the function that bumps takes one at
//! entry, and each loop that rewinds takes one more at the start of every turn.
//! A buffer bumped in a loop without its own mark piles up one block per turn
//! until the function returns, so the scratch probes are held to a mark count,
//! not only to the absence of `malloc`.
//!
//! The control half is the non-vacuity half: each control would be a dangling
//! pointer, a `free` of an arena address, a leaked string or an unbounded pile
//! if its buffer were bumped, so each must still reach the allocator.

use axle_codegen::OptLevel;

use axle_common::abi::symbol;

use axle_codegen_lowering::labels;

use super::support::{call_needle, function_body, raw_ir_at};

/// Directory of the samples this guard reads.
const MEMORY_DIR: &str = "tests/samples/compile_pass/memory";

/// The allocator entries a scratch buffer bumped in the arena must not reach.
const ALLOCATOR_CALLS: [&str; 5] = [
    symbol::MALLOC,
    symbol::CALLOC,
    symbol::FREE,
    symbol::HUGE_ALLOC,
    symbol::HUGE_FREE,
];

/// The marks a function that bumps takes whatever its loops do: its own, at
/// entry.
const FUNCTION_MARKS: usize = 1;

/// One function of one sample, and how many of its loops rewind per turn.
struct Probe {
    /// File stem of the sample under [`MEMORY_DIR`].
    sample: &'static str,
    /// The function whose buffers are under test.
    function: &'static str,
    /// The loops of `function` whose iteration keeps its arena storage, each of
    /// which takes a mark of its own every turn.
    rewinding_loops: usize,
}

/// Functions whose loop-body buffers are only indexed or measured, in loops
/// that rewind.
const SCRATCH: [Probe; 7] = [
    Probe {
        sample: "loop_arena_array_scratch",
        function: "rounds",
        rewinding_loops: 1,
    },
    Probe {
        sample: "loop_arena_array_beside_a_function_buffer",
        function: "main",
        rewinding_loops: 1,
    },
    Probe {
        sample: "loop_arena_array_break_continue",
        function: "skipping",
        rewinding_loops: 1,
    },
    Probe {
        sample: "loop_arena_array_recursion",
        function: "descend",
        rewinding_loops: 1,
    },
    Probe {
        sample: "loop_arena_array_loop_forms",
        function: "ranged",
        rewinding_loops: 2,
    },
    Probe {
        sample: "loop_arena_array_loop_forms",
        function: "repeated",
        rewinding_loops: 1,
    },
    Probe {
        sample: "loop_arena_array_loop_forms",
        function: "counted",
        rewinding_loops: 1,
    },
];

/// Functions whose loop-body buffers rewind per turn while an exception crosses
/// the loop. The handler releases the caught exception, so these are held to
/// the bump and the marks, not to the absence of every release.
const SCRATCH_BESIDE_AN_EXCEPTION: [Probe; 2] = [
    Probe {
        sample: "loop_arena_array_exceptions",
        function: "caught_inside",
        rewinding_loops: 1,
    },
    Probe {
        sample: "loop_arena_array_exceptions",
        function: "caught_outside",
        rewinding_loops: 2,
    },
];

/// Functions whose loop-body buffer outlives its turn, one reason each: carried
/// into an outer local, returned, handed to an `own` parameter, holding strings.
const OUTLIVES_THE_TURN: [&str; 4] = ["carried", "returned", "given", "owning"];

/// The sample holding every control.
const CONTROLS: &str = "loop_arena_array_controls";

/// The module of `sample`, as codegen emitted it.
fn ir_of(sample: &str) -> String {
    raw_ir_at(&format!("{MEMORY_DIR}/{sample}.axle"), OptLevel::O3)
}

/// How many call sites of `callee` `body` holds, the `declare` of it elsewhere in
/// the module not being one.
fn call_count(body: &str, callee: &str) -> usize {
    body.lines()
        .filter(|line| line.contains("call ") && line.contains(&call_needle(callee)))
        .count()
}

/// `true` when `body` calls `callee`.
fn calls(body: &str, callee: &str) -> bool {
    call_count(body, callee) > 0
}

/// `true` when `body` calls the allocator for fresh storage.
fn allocates_from_the_allocator(body: &str) -> bool {
    calls(body, symbol::MALLOC) || calls(body, symbol::CALLOC)
}

/// `true` when `body` hands storage back to the allocator.
fn releases_to_the_allocator(body: &str) -> bool {
    calls(body, symbol::FREE) || calls(body, symbol::HUGE_FREE)
}

/// `true` when `body` computes any `arena.*` value, which is how a bump names
/// what it hands out.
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

/// Require that `probe`'s buffers are bumped and that every rewinding loop
/// takes its own mark and rewinds to it, beside the function's.
fn assert_bumped_and_rewound_per_turn(probe: &Probe, body: &str) {
    assert!(
        uses_the_arena(body) || calls(body, symbol::ARENA_ALLOC_SLOW),
        "`{}` declares its scratch in a loop that rewinds, which is an arena bump:\n{body}",
        probe.function
    );
    let scopes = FUNCTION_MARKS + probe.rewinding_loops;
    assert!(
        arena_marks(body) >= scopes,
        "`{}` must take a mark at entry and one per turn of each of its {} rewinding \
         loops, {scopes} in all:\n{body}",
        probe.function,
        probe.rewinding_loops
    );
    assert!(
        call_count(body, symbol::ARENA_RESET_TO_MARK) >= scopes
            && body.contains(labels::LL_ARENA_RESET_UNCHANGED),
        "`{}` must rewind at the end of every turn as well as at its exit:\n{body}",
        probe.function
    );
}

#[test]
fn test_loop_arena_array_scratch_bumps_rewinds_per_turn_and_calls_no_allocator() {
    for probe in &SCRATCH {
        let ir = ir_of(probe.sample);
        let body = function_body(&ir, probe.function);
        assert_bumped_and_rewound_per_turn(probe, body);
        for allocator in ALLOCATOR_CALLS {
            assert!(
                !calls(body, allocator),
                "`{}` reaches `{allocator}` for a buffer its turn's rewind reclaims:\n{body}",
                probe.function
            );
        }
    }
}

#[test]
fn test_loop_arena_array_scratch_crossed_by_an_exception_still_rewinds_per_turn() {
    for probe in &SCRATCH_BESIDE_AN_EXCEPTION {
        let ir = ir_of(probe.sample);
        let body = function_body(&ir, probe.function);
        assert_bumped_and_rewound_per_turn(probe, body);
        assert!(
            !allocates_from_the_allocator(body),
            "`{}` reaches the allocator for a scratch buffer its turn reclaims:\n{body}",
            probe.function
        );
    }
}

#[test]
fn test_loop_arena_array_buffer_that_outlives_its_turn_stays_on_the_allocator() {
    let ir = ir_of(CONTROLS);
    for function in OUTLIVES_THE_TURN {
        let body = function_body(&ir, function);
        assert!(
            allocates_from_the_allocator(body),
            "`{function}` hands its buffer past the turn, so it stays on the allocator:\n{body}"
        );
        assert!(
            !uses_the_arena(body),
            "`{function}` must not bump a buffer that outlives its turn:\n{body}"
        );
    }
}

/// The object stored outside the body keeps the loop from rewinding, so the
/// buffer the body keeps to itself is still freed by the heap each turn: a bump
/// there would pile up until the function returns, with no turn mark to rewind
/// to. The object's own bump is the function's, under its one mark.
#[test]
fn test_loop_arena_array_in_a_loop_that_cannot_rewind_stays_on_the_allocator() {
    let ir = ir_of(CONTROLS);
    let body = function_body(&ir, "beside_a_kept_object");
    assert!(
        allocates_from_the_allocator(body) && releases_to_the_allocator(body),
        "the buffer of a loop that cannot rewind is allocated and freed per turn:\n{body}"
    );
    assert!(
        arena_marks(body) <= FUNCTION_MARKS,
        "a loop whose object outlives the turn takes no mark of its own:\n{body}"
    );
}

/// How many of `body`'s marks read their cursor from `source`.
fn marks_reading(body: &str, source: &str) -> usize {
    let mark_load = format!("%{}", labels::LL_ARENA_MARK_CUR_LOAD);
    let from_source = format!("= load i64, ptr {source}");
    body.lines()
        .map(str::trim_start)
        .filter(|line| line.starts_with(&mark_load) && line.contains(&from_source))
        .count()
}

/// How many cursor slots `body` allocates.
fn cursor_slots(body: &str) -> usize {
    let slot = format!("%{}", labels::LL_ARENA_CURSOR_SLOT);
    body.lines()
        .map(str::trim_start)
        .filter(|line| line.starts_with(&slot) && line.contains("= alloca i64"))
        .count()
}

/// A turn's mark is where the function already stands, not where the cursor
/// global last was: the function bumps its own buffers in a slot and syncs the
/// global only before a call, so a turn marked from the global rewinds below a
/// buffer bumped before the loop and hands its bytes to the turn's scratch. The
/// samples read the overwritten buffer back; this names the shape.
#[test]
fn test_loop_arena_array_turn_marks_read_the_function_cursor_slot() {
    for probe in SCRATCH.iter().chain(&SCRATCH_BESIDE_AN_EXCEPTION) {
        let ir = ir_of(probe.sample);
        let body = function_body(&ir, probe.function);
        assert_eq!(
            marks_reading(body, &format!("@{}", symbol::ARENA_CURSOR)),
            FUNCTION_MARKS,
            "only `{}`'s entry mark seeds from the global; every turn's mark reads the \
             slot:\n{body}",
            probe.function
        );
        assert_eq!(
            cursor_slots(body),
            1,
            "`{}`'s scopes all bump one cursor slot:\n{body}",
            probe.function
        );
    }
}
