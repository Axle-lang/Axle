//! The arena matrix, scalar-buffer frame boundaries: the buffers whose lifetime
//! is not the frame's rewind, and the one placement that is not the arena's.
//!
//! A frame slot is one slot however often its declaration runs and the stack
//! frees it by popping; the arena is the placement for what the stack cannot
//! take. A buffer whose name is rebound, one freed by hand, and one declared in a
//! loop that cannot rewind per turn each have a release that is not a rewind, so
//! each keeps the allocator; one declared in a loop that rewinds is bumped and
//! reclaimed by that turn's rewind. Where one function holds two buffers with two
//! lifetimes, only the one that never leaves the call is bumped.
//!
//! Every case reads the emitted module as well as the answer.

use axle_codegen::{labels, OptLevel};

use super::alloc_stats::tally_at;
use super::arena_matrix_support::{
    allocates, arena_marks, assert_balanced_run, assert_heap_array, bumps_the_arena, raw_ir_of,
    releases,
};
use super::support::function_body;

/// The buffer's name is rebound, so the declared allocation is not all the name
/// reaches: the first block is released at the rebind, the second at the exit.
/// The fresh buffer reads as zeros at `0` and holds `2` at `1`, and its length is
/// `n + 1 = 5`: `0 + 2 + 5 = 7`.
const REBOUND: &str = r#"
@inline(never)
fn rebound(n : i64) : i64 {
    let mut a : i64[] = new i64[n];
    a[0] = 1;
    a = new i64[n + 1];
    a[1] = 2;
    let len : i64 = a.length;
    return a[0] + a[1] + len;
}

fn main() : i32 {
    let mut s : i64 = 0;
    while (s < 30) {
        if (rebound(4) != 7) { return 1; }
        s = s + 1;
    }
    return 0;
}
"#;

#[test]
fn test_arena_control_rebound_array_stays_on_the_allocator_and_balances() {
    assert_heap_array("am_rebound_ir", REBOUND, "rebound");
    assert_balanced_run("am_rebound", REBOUND);
}

/// A buffer freed by hand is released by that statement, and a rewind that also
/// reclaimed it would be a second release. `a[0] = 7` is read before the `drop`.
const HAND_FREED: &str = r#"
@inline(never)
fn hand_freed(n : i64) : i64 {
    let mut a : i64[] = new i64[n];
    a[0] = 7;
    let v : i64 = a[0];
    drop a;
    return v;
}

fn main() : i32 {
    let mut s : i64 = 0;
    while (s < 30) {
        if (hand_freed(4 + s % 5) != 7) { return 1; }
        s = s + 1;
    }
    return 0;
}
"#;

#[test]
fn test_arena_control_array_freed_by_hand_stays_on_the_allocator() {
    assert_heap_array("am_hand_freed_ir", HAND_FREED, "hand_freed");
    let ir = raw_ir_of(HAND_FREED, "am_hand_freed_release", OptLevel::O3);
    assert!(
        releases(function_body(&ir, "hand_freed")),
        "the statement that frees the buffer is an allocator release"
    );
    assert_balanced_run("am_hand_freed", HAND_FREED);
}

/// A constant region under the stack cap takes a frame slot, not the arena, even
/// when a lending callee reads it: the stack is preferred whenever the size is
/// known. `seed + i` over `16` slots is `16 * 3 + 120 = 168`.
#[test]
fn test_arena_control_small_constant_buffer_takes_a_frame_slot() {
    const SOURCE: &str = r#"
@inline(never)
fn total16(xs : i64[]) : i64 {
    let len : i64 = xs.length;
    let mut sum : i64 = 0;
    let mut i : i64 = 0;
    while (i < len) {
        sum = sum + xs[i];
        i = i + 1;
    }
    return sum;
}

@inline(never)
fn frame_slot(seed : i64) : i64 {
    let mut buf : i64[] = new i64[16];
    let mut i : i64 = 0;
    while (i < 16) {
        buf[i] = seed + i;
        i = i + 1;
    }
    return total16(buf);
}

fn main() : i32 {
    if (frame_slot(3) != 168) { return 1; }
    return 0;
}
"#;
    let ir = raw_ir_of(SOURCE, "am_frame_slot_ir", OptLevel::O3);
    let body = function_body(&ir, "frame_slot");
    assert!(
        body.lines().any(|line| {
            line.contains(labels::LL_FRAME_ARRAY_REGION) && line.contains(" = alloca ")
        }),
        "a constant-size buffer under the cap is a frame slot:\n{body}"
    );
    assert!(
        !bumps_the_arena(body) && !allocates(body),
        "the stack is preferred whenever the size is constant:\n{body}"
    );
    assert_balanced_run("am_frame_slot", SOURCE);
}

/// `buf[n - 1]` is `r + (n - 1)`; with `n = 8` the offset added each round.
const LAST_SLOT_OFFSET: u64 = 7;
const LOOP_LOW_ROUNDS: u64 = 10;
const LOOP_HIGH_ROUNDS: u64 = 40;
/// The marks of a function whose one loop rewinds: its own at entry, and the
/// loop's at every turn.
const LOOP_SCOPE_MARKS: usize = 2;

/// An allocation made in a loop body runs once per iteration. The body keeps
/// its buffer to the turn, so the loop rewinds at every turn's end and the
/// buffer is a bump the next turn reuses: no round reaches the allocator.
///
/// `buf[n - 1] = r + 7` for `n = 8`, so the total over `rounds` is
/// `rounds * (rounds - 1) / 2 + 7 * rounds`: `115` for ten rounds, `1060` for
/// forty.
fn looped_source(rounds: u64) -> String {
    const TEMPLATE: &str = r#"
@inline(never)
fn looped_scratch(rounds : i64, n : i64) : i64 {
    let mut total : i64 = 0;
    let mut r : i64 = 0;
    while (r < rounds) {
        let mut buf : i64[] = new i64[n];
        let mut j : i64 = 0;
        while (j < n) {
            buf[j] = r + j;
            j = j + 1;
        }
        total = total + buf[n - 1];
        r = r + 1;
    }
    return total;
}

fn main() : i32 {
    if (looped_scratch(@ROUNDS@, 8) != @WANT@) { return 1; }
    return 0;
}
"#;
    let want = rounds * (rounds - 1) / 2 + LAST_SLOT_OFFSET * rounds;
    TEMPLATE
        .replace("@ROUNDS@", &rounds.to_string())
        .replace("@WANT@", &want.to_string())
}

#[test]
fn test_arena_buffer_declared_in_a_rewinding_loop_is_bumped_and_rewound_per_turn() {
    let source = looped_source(LOOP_LOW_ROUNDS);
    let ir = raw_ir_of(&source, "am_looped_ir", OptLevel::O3);
    let body = function_body(&ir, "looped_scratch");
    assert!(
        bumps_the_arena(body) && !allocates(body) && !releases(body),
        "a buffer the turn keeps to itself is a bump its rewind reclaims:\n{body}"
    );
    assert!(
        arena_marks(body) >= LOOP_SCOPE_MARKS,
        "the function marks at entry and the loop at every turn:\n{body}"
    );
    assert_balanced_run("am_looped", &source);
}

/// The tally says the same from the other side: a turn's bump is rewound before
/// the next, so more rounds reach the allocator no more often.
#[test]
fn test_arena_loop_buffer_allocations_do_not_grow_with_the_rounds() {
    let (low_allocs, low_frees) = tally_at(
        &looped_source(LOOP_LOW_ROUNDS),
        "am_looped_low",
        OptLevel::O0,
    );
    let (high_allocs, high_frees) = tally_at(
        &looped_source(LOOP_HIGH_ROUNDS),
        "am_looped_high",
        OptLevel::O0,
    );
    assert_eq!(low_allocs, low_frees, "the short run balances");
    assert_eq!(high_allocs, high_frees, "the long run balances");
    assert_eq!(
        high_allocs, low_allocs,
        "the rounds share one turn's bytes: {low_allocs} allocations for \
         {LOOP_LOW_ROUNDS} rounds, {high_allocs} for {LOOP_HIGH_ROUNDS}"
    );
}

/// The same loop beside an object stored where the next turn reads it, so the
/// turn cannot rewind. The buffer keeps the allocator, which frees it at each
/// round's end, where a bump per round would pile up until the function returns.
///
/// `last` ends holding the last round's `buf[n - 1]`, `rounds - 1 + 7`, which
/// the total gains on top of [`looped_source`]'s.
fn unrewound_source(rounds: u64) -> String {
    const TEMPLATE: &str = r#"
class Cell {
    pub(file) v : i64;
    constructor(v : i64) { self.v = v; }
}

@inline(never)
fn unrewound_scratch(rounds : i64, n : i64) : i64 {
    let mut last = new Cell(0);
    let mut total : i64 = 0;
    let mut r : i64 = 0;
    while (r < rounds) {
        let mut buf : i64[] = new i64[n];
        let mut j : i64 = 0;
        while (j < n) {
            buf[j] = r + j;
            j = j + 1;
        }
        total = total + buf[n - 1];
        last = new Cell(buf[n - 1]);
        r = r + 1;
    }
    return total + last.v;
}

fn main() : i32 {
    if (unrewound_scratch(@ROUNDS@, 8) != @WANT@) { return 1; }
    return 0;
}
"#;
    let last = rounds - 1 + LAST_SLOT_OFFSET;
    let want = rounds * (rounds - 1) / 2 + LAST_SLOT_OFFSET * rounds + last;
    TEMPLATE
        .replace("@ROUNDS@", &rounds.to_string())
        .replace("@WANT@", &want.to_string())
}

#[test]
fn test_arena_control_buffer_in_a_loop_that_cannot_rewind_stays_on_the_allocator() {
    let source = unrewound_source(LOOP_LOW_ROUNDS);
    let ir = raw_ir_of(&source, "am_unrewound_ir", OptLevel::O3);
    let body = function_body(&ir, "unrewound_scratch");
    assert!(
        allocates(body) && releases(body),
        "a buffer of a loop that cannot rewind is allocated and freed per turn:\n{body}"
    );
    assert!(
        arena_marks(body) < LOOP_SCOPE_MARKS,
        "a loop that cannot rewind takes no mark of its own:\n{body}"
    );
    let (low_allocs, _) = tally_at(&source, "am_unrewound_low", OptLevel::O0);
    let (high_allocs, _) = tally_at(
        &unrewound_source(LOOP_HIGH_ROUNDS),
        "am_unrewound_high",
        OptLevel::O0,
    );
    assert!(
        high_allocs >= low_allocs + (LOOP_HIGH_ROUNDS - LOOP_LOW_ROUNDS),
        "each round of a loop that cannot rewind allocates its own buffer: \
         {low_allocs} for {LOOP_LOW_ROUNDS} rounds, {high_allocs} for {LOOP_HIGH_ROUNDS}"
    );
    assert_balanced_run("am_unrewound", &source);
}

/// One function owns two buffers with different lifetimes: `tmp` never leaves the
/// call and `out` is returned, so only `tmp` is bumped and the rewind must not
/// reclaim `out`. Each result is read after later calls ran.
///
/// `tmp[i] = i * i` and `out[i] = tmp[i] + tmp[n - 1 - i]`. For `n = 6` that is
/// `out[0] = 0 + 25 = 25` and `out[2] = 4 + 9 = 13`; for `n = 7`,
/// `out[0] = 0 + 36 = 36` and `out[3] = 9 + 9 = 18`.
#[test]
fn test_arena_control_returned_buffer_beside_a_scratch_splits_the_lifetimes() {
    const SOURCE: &str = r#"
@inline(never)
fn build_pair(n : i64) : i64[] {
    let mut tmp : i64[] = new i64[n];
    let mut out : i64[] = new i64[n];
    let mut i : i64 = 0;
    while (i < n) {
        tmp[i] = i * i;
        i = i + 1;
    }
    i = 0;
    while (i < n) {
        out[i] = tmp[i] + tmp[n - 1 - i];
        i = i + 1;
    }
    return out;
}

fn main() : i32 {
    let first : i64[] = build_pair(6);
    let second : i64[] = build_pair(7);
    let mut s : i64 = 0;
    while (s < 100) {
        let n : i64 = 6 + s % 3;
        let r : i64[] = build_pair(n);
        let len : i64 = r.length;
        if (len != n) { return 1; }
        s = s + 1;
    }
    if (first[0] != 25) { return 2; }
    if (first[2] != 13) { return 3; }
    if (second[0] != 36) { return 4; }
    if (second[3] != 18) { return 5; }
    return 0;
}
"#;
    let ir = raw_ir_of(SOURCE, "am_beside_scratch_ir", OptLevel::O3);
    let body = function_body(&ir, "build_pair");
    assert!(
        bumps_the_arena(body),
        "the scratch `tmp` never leaves `build_pair`, so it is a bump:\n{body}"
    );
    assert!(
        allocates(body),
        "the returned `out` outlives `build_pair`, so it stays on the allocator:\n{body}"
    );
    assert!(
        !releases(body),
        "`build_pair` releases nothing: the caller owns `out`, the rewind owns `tmp`:\n{body}"
    );
    assert_balanced_run("am_beside_scratch", SOURCE);
}
