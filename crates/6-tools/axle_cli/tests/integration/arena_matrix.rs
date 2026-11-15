//! The arena matrix, scalar buffers: a `new T[n]` whose count is known only at
//! run time, and which nothing but its frame reaches, is bump-allocated and
//! reclaimed by its function's rewind.
//!
//! The placement leaves no trace in a program's output: a buffer served by the
//! allocator and one served by the arena fill, sum and exit the same way. Each
//! case is therefore read twice — the program checks every value it computes
//! (derived by hand in the source), and the module codegen emitted is read for
//! the bump, the mark and the absence of an allocator call.
//!
//! Every function under test is `@inline(never)` and takes its count as a
//! parameter: a count the caller wrote as a literal would otherwise reach the
//! allocation as a literal and take a frame slot, which is a different tier.
//!
//! The sibling modules hold the rest of the family: array scopes (lending,
//! recursion, rewinds across calls, refusals, exceptions), array controls (what
//! must stay off the arena), finalizers and objects (class instances), and the
//! support module (the harness).

use super::arena_matrix_support::{assert_arena_array, assert_balanced_run};

/// Sum of `3 * i` over `i` in `0..50`: `3 * (49 * 50 / 2) = 3675`.
const SUM_SCRATCH: &str = r#"
@inline(never)
fn bump_sum(n : i64) : i64 {
    let mut buf : i64[] = new i64[n];
    let mut i : i64 = 0;
    while (i < n) {
        buf[i] = i * 3;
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
    if (bump_sum(50) != 3675) { return 1; }
    return 0;
}
"#;

/// The scratch is written, read and measured, so the answer is the closed form:
/// a buffer handed overlapping or short storage changes it.
#[test]
fn test_arena_array_dynamic_count_sum_matches_the_closed_form() {
    assert_balanced_run("am_sum_closed_form", SUM_SCRATCH);
}

/// The placement itself: a bump named `arena.*`, a mark taken at entry, a rewind
/// that compares the counts, and no allocator call for a buffer the rewind
/// reclaims. An allocator fallback computes the same sum, so only this reads it.
#[test]
fn test_arena_array_dynamic_count_bumps_and_rewinds_without_the_allocator() {
    assert_arena_array("am_sum_ir", SUM_SCRATCH, "bump_sum");
}

/// Arena memory is reused and not cleared, while `new T[n]` must read as zeros.
///
/// `dirty` stamps every slot of a 64-slot buffer and rewinds; `untouched_sum`
/// then bumps over the same bytes — at 64 and at 128 slots, so the second reaches
/// past the stamped span too — and reads every slot before writing any. The sum
/// is `0` only when the allocation clears what it hands out. Repeated twenty
/// times with a different stamp, so a clear that happens to match one stamp
/// does not pass.
#[test]
fn test_arena_array_second_call_reads_zeros_over_recycled_memory() {
    const SOURCE: &str = r#"
@inline(never)
fn dirty(n : i64, stamp : i64) : i64 {
    let mut buf : i64[] = new i64[n];
    let mut i : i64 = 0;
    while (i < n) {
        buf[i] = stamp;
        i = i + 1;
    }
    return buf[n - 1];
}

@inline(never)
fn untouched_sum(n : i64) : i64 {
    let mut buf : i64[] = new i64[n];
    let mut sum : i64 = 0;
    let mut i : i64 = 0;
    while (i < n) {
        sum = sum + buf[i];
        i = i + 1;
    }
    return sum;
}

fn main() : i32 {
    let mut round : i64 = 1;
    while (round <= 20) {
        let stamp : i64 = round * 1000 + 7;
        if (dirty(64, stamp) != stamp) { return 1; }
        if (untouched_sum(64) != 0) { return 2; }
        if (untouched_sum(128) != 0) { return 3; }
        round = round + 1;
    }
    return 0;
}
"#;
    assert_balanced_run("am_zeros_after_dirty", SOURCE);
    assert_arena_array("am_zeros_after_dirty_ir", SOURCE, "untouched_sum");
}

/// `f64` elements: `0.5 * i` is exact in binary, so the sum over `i` in `0..20`
/// is `0.5 * 190 = 95.0` with no rounding to excuse a wrong slot.
#[test]
fn test_arena_array_f64_elements_sum_exactly() {
    const SOURCE: &str = r#"
@inline(never)
fn half_sums(n : i64) : f64 {
    let mut buf : f64[] = new f64[n];
    let mut i : i64 = 0;
    while (i < n) {
        buf[i] = (i as f64) * 0.5;
        i = i + 1;
    }
    let mut sum : f64 = 0.0;
    i = 0;
    while (i < n) {
        sum = sum + buf[i];
        i = i + 1;
    }
    return sum;
}

fn main() : i32 {
    let s : f64 = half_sums(20);
    if (s != 95.0) { return 1; }
    return 0;
}
"#;
    assert_balanced_run("am_f64_sum", SOURCE);
    assert_arena_array("am_f64_sum_ir", SOURCE, "half_sums");
}

/// `bool` elements, one byte each: the slots at even indices of `0..25` are
/// `0, 2, ..., 24`, thirteen of them, and every other slot reads back `false`.
#[test]
fn test_arena_array_bool_elements_count_the_even_slots() {
    const SOURCE: &str = r#"
@inline(never)
fn even_slots(n : i64) : i64 {
    let mut flags : bool[] = new bool[n];
    let mut i : i64 = 0;
    while (i < n) {
        flags[i] = (i % 2 == 0);
        i = i + 1;
    }
    let mut hits : i64 = 0;
    i = 0;
    while (i < n) {
        if (flags[i]) { hits = hits + 1; }
        i = i + 1;
    }
    return hits;
}

fn main() : i32 {
    if (even_slots(25) != 13) { return 1; }
    return 0;
}
"#;
    assert_balanced_run("am_bool_even", SOURCE);
    assert_arena_array("am_bool_even_ir", SOURCE, "even_slots");
}

/// `u8` elements holding `(7 * i) % 256` for `i` in `0..100`.
///
/// Three runs of the residue: `i` in `0..=36` stays below 256 and sums to
/// `7 * 666 = 4662`; `i` in `37..=73` loses one 256 and sums to
/// `7 * 2035 - 256 * 37 = 4773`; `i` in `74..=99` loses two and sums to
/// `7 * 2249 - 512 * 26 = 2431`. Total `4662 + 4773 + 2431 = 11866`.
#[test]
fn test_arena_array_u8_elements_checksum_follows_the_residues() {
    const SOURCE: &str = r#"
@inline(never)
fn byte_checksum(n : i64) : i64 {
    let mut bytes : u8[] = new u8[n];
    let mut i : i64 = 0;
    while (i < n) {
        bytes[i] = ((i * 7) % 256) as u8;
        i = i + 1;
    }
    let mut sum : i64 = 0;
    i = 0;
    while (i < n) {
        sum = sum + (bytes[i] as i64);
        i = i + 1;
    }
    return sum;
}

fn main() : i32 {
    if (byte_checksum(100) != 11866) { return 1; }
    return 0;
}
"#;
    assert_balanced_run("am_u8_checksum", SOURCE);
    assert_arena_array("am_u8_checksum_ir", SOURCE, "byte_checksum");
}

/// `.length` of an arena buffer is the count it was asked for, read from the
/// header the bump writes: `37 + 5 = 42` and `1 + 5 = 6`.
#[test]
fn test_arena_array_length_reports_the_runtime_count() {
    const SOURCE: &str = r#"
@inline(never)
fn measured(n : i64) : i64 {
    let mut buf : i64[] = new i64[n];
    buf[0] = 5;
    let len : i64 = buf.length;
    return len + buf[0];
}

fn main() : i32 {
    if (measured(37) != 42) { return 1; }
    if (measured(1) != 6) { return 2; }
    return 0;
}
"#;
    assert_balanced_run("am_length", SOURCE);
    assert_arena_array("am_length_ir", SOURCE, "measured");
}

/// A count of zero is a valid empty buffer: a header and no slots. The loops over
/// it do not run, `.length` is `0`, and the buffer after it is not corrupted by
/// a header that was bumped short. `0 * 100 + 0 = 0` and `3 * 100 + 0 = 300`.
#[test]
fn test_arena_array_zero_count_is_an_empty_buffer() {
    const SOURCE: &str = r#"
@inline(never)
fn empty_scratch(n : i64) : i64 {
    let mut buf : i64[] = new i64[n];
    let len : i64 = buf.length;
    let mut sum : i64 = 0;
    let mut i : i64 = 0;
    while (i < len) {
        sum = sum + buf[i];
        i = i + 1;
    }
    return len * 100 + sum;
}

fn main() : i32 {
    if (empty_scratch(0) != 0) { return 1; }
    if (empty_scratch(3) != 300) { return 2; }
    if (empty_scratch(0) != 0) { return 3; }
    return 0;
}
"#;
    assert_balanced_run("am_zero_count", SOURCE);
    assert_arena_array("am_zero_count_ir", SOURCE, "empty_scratch");
}

/// Buffers of four element widths bumped in one frame: a `u8` run leaves the
/// cursor unaligned for the `f64` header that follows, so a missing round-up or
/// an overlapping bump corrupts a neighbour.
///
/// For `n = 10`: `sum(a) = 45`, `sum(i * i) = 285`, four `true` slots
/// (`0, 3, 6, 9`), and `sum(b) = 22.5`, doubled to `45`. Total
/// `45 + 285 + 4 + 45 = 379`.
#[test]
fn test_arena_array_four_element_widths_share_a_frame_without_overlap() {
    const SOURCE: &str = r#"
@inline(never)
fn mixed_widths(n : i64) : i64 {
    let mut a : u8[] = new u8[n];
    let mut b : f64[] = new f64[n];
    let mut c : bool[] = new bool[n];
    let mut d : i64[] = new i64[n];
    let mut i : i64 = 0;
    while (i < n) {
        a[i] = i as u8;
        b[i] = (i as f64) * 0.5;
        c[i] = (i % 3 == 0);
        d[i] = i * i;
        i = i + 1;
    }
    let mut total : i64 = 0;
    let mut half_sum : f64 = 0.0;
    i = 0;
    while (i < n) {
        total = total + (a[i] as i64) + d[i];
        half_sum = half_sum + b[i];
        if (c[i]) { total = total + 1; }
        i = i + 1;
    }
    return total + ((half_sum * 2.0) as i64);
}

fn main() : i32 {
    if (mixed_widths(10) != 379) { return 1; }
    return 0;
}
"#;
    assert_balanced_run("am_mixed_widths", SOURCE);
    assert_arena_array("am_mixed_widths_ir", SOURCE, "mixed_widths");
}
