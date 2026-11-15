//! Huge tier: a buffer of at least 2 MiB is mapped by the runtime's huge
//! allocator and released by the dispatcher that asks which allocator served
//! it, never by a bare `free`.
//!
//! Releasing a mapping with `free`, or a libc block with `munmap`, balances in
//! a counter and answers correctly on every input a small program can carry;
//! the fault shows only on a machine that mapped. So each scenario reads the
//! module for the allocator entry and the release entry, runs the program for
//! the values at the far end of the buffer, and holds the tally to balance.
//! The sub-threshold twin is the non-vacuity half: a guard that only looked at
//! the huge functions would pass on a compiler that sent everything there.
//!
//! The sizes are chosen with a wide margin on both sides of the threshold, so
//! a header or an alignment rounding cannot move a buffer across it:
//! 300 000 `i64` slots are 2 400 000 bytes, above 2 MiB; 200 000 are
//! 1 600 000, below it.

use axle_common::abi::symbol;

use super::tier_matrix_support::{assert_balanced, EmittedModule};

/// A huge buffer returned from its factory is mapped there and released by the
/// dispatcher in the caller.
///
/// Slots 0 and 299 999 hold 7 and 11 and slot 150 000 is untouched, so the
/// caller reads 7 + 11 + 0 = 18. Zeroed slots must read 0 whether the pages
/// came from the kernel or from a fallback allocation.
#[test]
fn test_huge_returned_buffer_is_mapped_by_the_factory_and_released_by_the_dispatcher() {
    const EXPECTED_EXIT: i32 = 18;
    const SOURCE: &str = r#"
@inline(never)
fn make_huge() : i64[] {
    let mut b : i64[] = new i64[300000];
    b[0] = 7;
    b[299999] = 11;
    return b;
}

fn main() : i32 {
    let b : i64[] = make_huge();
    return (b[0] + b[299999] + b[150000]) as i32;
}
"#;
    let module = EmittedModule::emit(SOURCE, "huge_returned");
    let factory = module.function("make_huge");
    factory.assert_allocates_from_huge_tier("2 400 000 bytes is past the huge threshold");
    factory.assert_never_calls(symbol::FREE, "the caller owns the returned mapping");
    factory.assert_never_calls(symbol::HUGE_FREE, "the caller owns the returned mapping");
    let caller = module.function("main");
    caller.assert_calls(
        symbol::HUGE_FREE,
        "a dynamic `T[]` binding is released through the tier dispatcher",
    );
    caller.assert_never_calls(symbol::FREE, "a mapping must not reach libc `free`");
    assert_balanced("huge_returned", SOURCE, EXPECTED_EXIT, 1);
}

/// Writes spread across a huge buffer and at its last slot read back intact.
///
/// The buffer is handed to a consumer that owns it: a buffer confined to its
/// function is a frame-bounded arena bump whatever its size, so only a buffer
/// that outlives the writer reaches the mapped tier. The consumer reads it and
/// releases it through the dispatcher.
///
/// Slots 0, 1000, ..., 299 000 take their own index divided by 1000, which sums
/// to 0 + 1 + ... + 299 = 299 * 300 / 2 = 44 850. Slot 299 999 takes 5 and is
/// not a multiple of 1000, and slot 299 998 is never written, so the total is
/// 44 850 + 5 + 0 = 44 855. A mapping shorter than requested faults on the last
/// slot; a buffer that was not zeroed reads garbage at 299 998.
#[test]
fn test_huge_buffer_holds_writes_across_its_whole_length() {
    const SOURCE: &str = r#"
@inline(never)
fn total(own b : i64[]) : i64 {
    let mut sum : i64 = 0;
    let mut k : i64 = 0;
    while (k < 300) { sum = sum + b[k * 1000]; k = k + 1; }
    return sum + b[299999] + b[299998];
}

@inline(never)
fn stripes() : i64 {
    let mut b : i64[] = new i64[300000];
    let mut k : i64 = 0;
    while (k < 300) { b[k * 1000] = k; k = k + 1; }
    b[299999] = 5;
    return total(b);
}

fn main() : i32 {
    if (stripes() != 44855) { return 1; }
    return 0;
}
"#;
    const EXPECTED_EXIT: i32 = 0;
    let module = EmittedModule::emit(SOURCE, "huge_stripes");
    let stripes = module.function("stripes");
    stripes.assert_allocates_from_huge_tier("the buffer is past the huge threshold");
    stripes.assert_never_calls(symbol::HUGE_FREE, "the consumer owns the mapping");
    let total = module.function("total");
    total.assert_calls(
        symbol::HUGE_FREE,
        "an owned parameter is released through the dispatcher",
    );
    total.assert_never_calls(symbol::FREE, "a mapping must not reach libc `free`");
    assert_balanced("huge_stripes", SOURCE, EXPECTED_EXIT, 1);
}

/// A huge buffer built in every iteration of a loop and handed to a consumer
/// that owns it balances, one mapping per round.
///
/// Rounds 0..4 store the round number at the last slot and read it back plus
/// the zero at slot 0: 0 + 1 + 2 + 3 = 6. Four mappings are made and four
/// released, so the floor on allocations is four.
#[test]
fn test_huge_local_in_a_loop_is_mapped_and_released_every_round() {
    const EXPECTED_EXIT: i32 = 6;
    const MAPPINGS: u64 = 4;
    const SOURCE: &str = r#"
@inline(never)
fn read_and_release(own b : i64[]) : i64 {
    return b[299999] + b[0];
}

@inline(never)
fn round(k : i64) : i64 {
    let mut b : i64[] = new i64[300000];
    b[299999] = k;
    return read_and_release(b);
}

fn main() : i32 {
    let mut total : i64 = 0;
    for (i of 0..4) { total = total + round(i as i64); }
    return total as i32;
}
"#;
    let module = EmittedModule::emit(SOURCE, "huge_rounds");
    let round = module.function("round");
    round.assert_allocates_from_huge_tier("each round maps its own buffer");
    round.assert_never_calls(symbol::HUGE_FREE, "the consumer owns each mapping");
    let consumer = module.function("read_and_release");
    consumer.assert_calls(
        symbol::HUGE_FREE,
        "each round's mapping is released by the dispatcher",
    );
    consumer.assert_never_calls(symbol::FREE, "a mapping must not reach libc `free`");
    assert_balanced("huge_rounds", SOURCE, EXPECTED_EXIT, MAPPINGS);
}

/// A buffer below the threshold that outlives its writer stays on libc: the
/// writer allocates it with `malloc`, and the owning consumer, which cannot
/// name the tier, releases it through the dispatcher, which hands a libc block
/// back to `free`.
///
/// Slot 199 999 holds 5 and slot 1 holds 2, and the read-back is 5 + 2 = 7. The
/// size is above the frame cap and below the huge threshold.
#[test]
fn test_huge_threshold_twin_below_it_stays_on_libc() {
    const EXPECTED_EXIT: i32 = 7;
    const SOURCE: &str = r#"
@inline(never)
fn read_and_release(own b : i64[]) : i64 {
    return b[199999] + b[1];
}

@inline(never)
fn below() : i64 {
    let mut b = new i64[200000];
    b[199999] = 5;
    b[1] = 2;
    return read_and_release(b);
}

fn main() : i32 {
    return below() as i32;
}
"#;
    let module = EmittedModule::emit(SOURCE, "huge_twin");
    let below = module.function("below");
    below.assert_allocates_from_libc("1 600 000 bytes is below the huge threshold");
    below.assert_never_calls(symbol::HUGE_ALLOC, "a sub-threshold buffer is not mapped");
    below.assert_never_calls(symbol::HUGE_CALLOC, "a sub-threshold buffer is not mapped");
    below.assert_never_calls(symbol::HUGE_FREE, "the consumer owns the block");
    let consumer = module.function("read_and_release");
    consumer.assert_calls(
        symbol::HUGE_FREE,
        "the owner releases through the dispatcher",
    );
    assert_balanced("huge_twin", SOURCE, EXPECTED_EXIT, 1);
}

/// A huge buffer held in a field is released by the owner's teardown through
/// the dispatcher.
///
/// The slab maps 3 000 000 bytes, stores 7 at the first byte and 9 at the last,
/// and `main` adds them: 7 + 9 = 16. The release lives in the class's
/// destructor, so the whole module is searched for the dispatcher call rather
/// than one function. The floor of two is the slab and its buffer.
#[test]
fn test_huge_field_buffer_is_released_by_the_owners_destructor() {
    const EXPECTED_EXIT: i32 = 16;
    const ALLOCATION_FLOOR: u64 = 2;
    const SOURCE: &str = r#"
class Slab {
    pub(file) buf : i8[];
    constructor() {
        self.buf = new i8[3000000];
        self.buf[0] = 7 as i8;
        self.buf[2999999] = 9 as i8;
    }
}

@inline(never)
fn make() : Slab {
    let s : Slab = new Slab();
    return s;
}

fn main() : i32 {
    let s : Slab = make();
    return (s.buf[0] as i32) + (s.buf[2999999] as i32);
}
"#;
    let module = EmittedModule::emit(SOURCE, "huge_field");
    assert!(
        module.calls(symbol::HUGE_ALLOC) || module.calls(symbol::HUGE_CALLOC),
        "the slab's 3 000 000-byte buffer is mapped by the huge tier"
    );
    assert!(
        module.calls(symbol::HUGE_FREE),
        "the owner's destructor releases the mapping through the dispatcher"
    );
    assert_balanced("huge_field", SOURCE, EXPECTED_EXIT, ALLOCATION_FLOOR);
}
