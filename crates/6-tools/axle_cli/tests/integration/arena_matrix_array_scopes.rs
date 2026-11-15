//! The arena matrix, scalar buffers across scopes: what a buffer survives while
//! the frames around it bump and rewind.
//!
//! One chunk pool is shared by every live frame of a context, so a callee that
//! rewinds to the wrong mark recycles the storage its caller still reads, and a
//! caller that reads a recycled block sees another call's data. Each case below
//! keeps one frame's buffer live across other frames' bumps and checks it after.

use axle_codegen::OptLevel;
use axle_common::limits::STACK_ALLOC_BYTES_MAX;

use super::alloc_stats::tally_at;
use super::arena_matrix_support::{assert_arena_array, assert_balanced_run};

/// The byte width of an `i64` slot.
const SLOT_BYTES: u64 = 8;

/// A constant count one slot past what the stack cap holds. The template names
/// the count and its sum: `0 + 1 + ... + (count - 1)`.
const PAST_THE_CAP: &str = r#"
@inline(never)
fn constant_region() : i64 {
    let mut buf : i64[] = new i64[@COUNT@];
    let mut i : i64 = 0;
    while (i < @COUNT@) {
        buf[i] = i;
        i = i + 1;
    }
    let len : i64 = buf.length;
    let mut sum : i64 = 0;
    i = 0;
    while (i < len) {
        sum = sum + buf[i];
        i = i + 1;
    }
    return sum;
}

fn main() : i32 {
    if (constant_region() != @WANT@) { return 1; }
    return 0;
}
"#;

/// A literal count whose region the frame cannot take is the arena's shape, as a
/// run-time count is. The sum of a slot-sized region past the cap is exact in
/// `i64`, so a buffer served short shows as a wrong number.
fn past_the_cap_source() -> String {
    let count = STACK_ALLOC_BYTES_MAX / SLOT_BYTES + 1;
    let want = count * (count - 1) / 2;
    PAST_THE_CAP
        .replace("@COUNT@", &count.to_string())
        .replace("@WANT@", &want.to_string())
}

#[test]
fn test_arena_array_constant_count_past_the_stack_cap_bumps_in_the_arena() {
    let source = past_the_cap_source();
    assert_balanced_run("am_past_the_cap", &source);
    assert_arena_array("am_past_the_cap_ir", &source, "constant_region");
}

/// A buffer larger than one 64 KiB chunk is served outside the chunk list, and
/// the rewind must still give it back. `12000` slots are `96000` bytes. The slot
/// `i` holds `i % 10`: `1200` full cycles of `0 + ... + 9 = 45` give `54000`, and
/// the last slot is `9`, so each call answers `54009`. Forty calls, so a block
/// never returned grows the process each time.
#[test]
fn test_arena_array_beyond_one_chunk_is_served_and_reclaimed_on_every_call() {
    const SOURCE: &str = r#"
@inline(never)
fn big_scratch(n : i64) : i64 {
    let mut buf : i64[] = new i64[n];
    let mut i : i64 = 0;
    while (i < n) {
        buf[i] = i % 10;
        i = i + 1;
    }
    let mut sum : i64 = 0;
    i = 0;
    while (i < n) {
        sum = sum + buf[i];
        i = i + 1;
    }
    return sum + buf[n - 1];
}

fn main() : i32 {
    let mut r : i64 = 0;
    while (r < 40) {
        if (big_scratch(12000) != 54009) { return 1; }
        r = r + 1;
    }
    return 0;
}
"#;
    assert_balanced_run("am_big_scratch", SOURCE);
    assert_arena_array("am_big_scratch_ir", SOURCE, "big_scratch");
}

/// A buffer lent to callees that only read it and answer a number stays
/// confined to its frame: neither callee keeps it and neither result can name it.
///
/// `total` sums `1..=40` to `820`; `first_and_last` reads `1 + 40 = 41`. The
/// answer packs both as `820 * 1000 + 41 = 820041`.
#[test]
fn test_arena_array_lent_to_reading_callees_stays_in_the_arena() {
    const SOURCE: &str = r#"
@inline(never)
fn total(xs : i64[]) : i64 {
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
fn first_and_last(xs : i64[]) : i64 {
    let len : i64 = xs.length;
    return xs[0] + xs[len - 1];
}

@inline(never)
fn lend_scratch(n : i64) : i64 {
    let mut buf : i64[] = new i64[n];
    let mut i : i64 = 0;
    while (i < n) {
        buf[i] = i + 1;
        i = i + 1;
    }
    return total(buf) * 1000 + first_and_last(buf);
}

fn main() : i32 {
    if (lend_scratch(40) != 820041) { return 1; }
    return 0;
}
"#;
    assert_balanced_run("am_lent_scratch", SOURCE);
    assert_arena_array("am_lent_scratch_ir", SOURCE, "lend_scratch");
}

/// Every frame of a recursion owns a scratch buffer, and each callee rewinds to
/// the mark it took on entry, which lies above its caller's buffer. The caller
/// reads its own only after the recursive call returned.
///
/// Level `d` adds `buf[0] + buf[n - 1] = d + (d + n - 1) = 2d + n - 1`, so the
/// total over `d` in `0..=200` with `n = 64` is `200 * 201 + 201 * 63 = 52863`.
/// The `201` frames of `528` bytes cross a 64 KiB chunk.
#[test]
fn test_arena_array_every_recursive_frame_keeps_its_own_scratch() {
    const SOURCE: &str = r#"
fn frame_depth(d : i64, n : i64) : i64 {
    let mut buf : i64[] = new i64[n];
    let mut i : i64 = 0;
    while (i < n) {
        buf[i] = d + i;
        i = i + 1;
    }
    let mut below : i64 = 0;
    if (d > 0) {
        below = frame_depth(d - 1, n);
    }
    return below + buf[0] + buf[n - 1];
}

fn main() : i32 {
    let mut rep : i64 = 0;
    while (rep < 5) {
        if (frame_depth(200, 64) != 52863) { return 1; }
        rep = rep + 1;
    }
    return 0;
}
"#;
    assert_balanced_run("am_recursive_scratch", SOURCE);
    assert_arena_array("am_recursive_scratch_ir", SOURCE, "frame_depth");
}

/// A buffer allocated before a loop of calls survives the rewinds those calls
/// take. `keep` sums `1 + ... + 16 = 136`; `inner_stamp` answers its stamp
/// `100 + r` for `r` in `0..20`, which sums to `2000 + 190 = 2190`. Total `2326`.
#[test]
fn test_arena_array_outer_buffer_survives_the_rewinds_of_its_callees() {
    const SOURCE: &str = r#"
@inline(never)
fn inner_stamp(n : i64, stamp : i64) : i64 {
    let mut buf : i64[] = new i64[n];
    let mut i : i64 = 0;
    while (i < n) {
        buf[i] = stamp;
        i = i + 1;
    }
    return buf[n - 1];
}

@inline(never)
fn keep_across_calls(n : i64) : i64 {
    let mut keep : i64[] = new i64[n];
    let mut i : i64 = 0;
    while (i < n) {
        keep[i] = i + 1;
        i = i + 1;
    }
    let mut acc : i64 = 0;
    let mut r : i64 = 0;
    while (r < 20) {
        acc = acc + inner_stamp(n, 100 + r);
        r = r + 1;
    }
    let mut kept : i64 = 0;
    i = 0;
    while (i < n) {
        kept = kept + keep[i];
        i = i + 1;
    }
    return kept + acc;
}

fn main() : i32 {
    if (keep_across_calls(16) != 2326) { return 1; }
    return 0;
}
"#;
    assert_balanced_run("am_keep_across_calls", SOURCE);
    assert_arena_array("am_keep_across_calls_ir", SOURCE, "keep_across_calls");
}

/// The rounds the flat-tally pair runs: a multiple of the size cycle, so the
/// closed form below holds for both.
const LOW_ROUNDS: u64 = 16;
const HIGH_ROUNDS: u64 = 160;
/// The counts cycle through `32 + r % 8`: eight values per cycle.
const CYCLE_LENGTH: u64 = 8;
/// `0 + 1 + ... + 7`, the offsets one cycle adds to the base.
const CYCLE_OFFSET_SUM: u64 = 28;
/// The last slot `flat_scratch(32)` reads is `31`: the base every round adds.
const BASE_LAST_SLOT: u64 = 31;

/// A function called `rounds` times, each answering the last slot index of the
/// buffer it was asked for: `31 + r % 8`, summed over the rounds.
fn flat_source(rounds: u64) -> String {
    const TEMPLATE: &str = r#"
@inline(never)
fn flat_scratch(n : i64) : i64 {
    let mut buf : i64[] = new i64[n];
    let mut i : i64 = 0;
    while (i < n) {
        buf[i] = i;
        i = i + 1;
    }
    return buf[n - 1];
}

fn main() : i32 {
    let mut acc : i64 = 0;
    let mut r : i64 = 0;
    while (r < @ROUNDS@) {
        acc = acc + flat_scratch(32 + r % 8);
        r = r + 1;
    }
    if (acc != @WANT@) { return 1; }
    return 0;
}
"#;
    let want = rounds * BASE_LAST_SLOT + rounds / CYCLE_LENGTH * CYCLE_OFFSET_SUM;
    TEMPLATE
        .replace("@ROUNDS@", &rounds.to_string())
        .replace("@WANT@", &want.to_string())
}

/// A function that reuses its arena allocates nothing per call: ten times the
/// calls leaves the allocation tally where it was. A buffer that fell back to the
/// allocator adds one per call, and the two tallies differ by the extra rounds.
#[test]
fn test_arena_array_repeated_calls_leave_the_allocation_tally_flat() {
    let (low_allocs, low_frees) = tally_at(&flat_source(LOW_ROUNDS), "am_flat_low", OptLevel::O0);
    let (high_allocs, high_frees) =
        tally_at(&flat_source(HIGH_ROUNDS), "am_flat_high", OptLevel::O0);
    assert_eq!(
        low_allocs, low_frees,
        "the short run releases what it allocates"
    );
    assert_eq!(
        high_allocs, high_frees,
        "the long run releases what it allocates"
    );
    assert_eq!(
        low_allocs, high_allocs,
        "{HIGH_ROUNDS} calls allocate what {LOW_ROUNDS} calls do: the buffer is not the allocator's"
    );
}
