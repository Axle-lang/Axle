//! The arena matrix, class instances parked in an outer local: the shape that
//! keeps an object off the stack (it outlives its block) and in the arena (it
//! never leaves the frame), and what that costs the values the program reads
//! back through it.
//!
//! Each round builds a node and publishes it to a local declared before the loop;
//! the next round reads the one before it. A rewind that reclaimed the node at
//! the end of its round would hand the next round recycled storage, a chunk swap
//! that left a stale base or cap would hand it a pointer into the wrong chunk,
//! and an alignment round-up that went missing would misplace a field. All three
//! are wrong *numbers* and not crashes, so the cases check values every round.

use axle_codegen::OptLevel;
use axle_common::abi::symbol;

use super::alloc_stats::tally_at;
use super::arena_matrix_support::{
    allocates, arena_marks, assert_balanced_run, bumps_the_arena, calls, raw_ir_of, releases,
};
use super::support::function_body;

/// The plain-data class every tier reads: one `i64`, no destructor.
const NODE_CLASS: &str = "
class Node {
    pub(file) value : i64;

    constructor(v : i64) {
        self.value = v;
    }
}
";

/// A function that parks each round's node in an outer local and reads the
/// previous one at the start of the next round. `prev` holds `Node(i - 1)` when
/// round `i` reads it, so the answer is `0 + 1 + ... + (n - 1) = n * (n - 1) / 2`.
const PLAIN_RUN: &str = "
@inline(never)
fn parked_run(n : i64) : i64 {
    let mut prev : Node = new Node(0);
    let mut acc : i64 = 0;
    let mut i : i64 = 1;
    while (i <= n) {
        let cur : Node = new Node(i);
        acc = acc + prev.value;
        prev = cur;
        i = i + 1;
    }
    return acc;
}
";

/// The whole program around [`PLAIN_RUN`]: the class, the function and a `main`.
fn plain_program(main: &str) -> String {
    format!("{NODE_CLASS}{PLAIN_RUN}{main}")
}

/// A `main` that checks `parked_run(count)` against its closed form.
fn plain_main(count: u64) -> String {
    let want = count * (count - 1) / 2;
    format!(
        "
fn main() : i32 {{
    if (parked_run({count}) != {want}) {{ return 1; }}
    return 0;
}}
"
    )
}

/// The rounds of the short answer: `0 + ... + 99 = 4950`.
const SHORT_RUN: u64 = 100;
/// Enough nodes to swap the active chunk several times while `prev` still names
/// one from the chunk before.
const CHUNK_SWAPPING_RUN: u64 = 30_000;

#[test]
fn test_arena_object_parked_in_an_outer_local_reads_back_each_round() {
    assert_balanced_run("am_obj_plain_run", &plain_program(&plain_main(SHORT_RUN)));
}

/// `30000` nodes of eight bytes are several 64 KiB chunks: the loop takes the
/// slow path and swaps the active chunk more than once, and every round reads the
/// node of the round before, which may sit in the chunk the swap left. The sum
/// `0 + ... + 29999 = 449985000` is wrong when a base or a cap went stale.
#[test]
fn test_arena_object_chain_across_chunk_swaps_keeps_every_value() {
    assert_balanced_run(
        "am_obj_chunk_swaps",
        &plain_program(&plain_main(CHUNK_SWAPPING_RUN)),
    );
}

/// The placement of the plain-data case: bumped, marked, rewound, and neither
/// the allocator nor a finalizer bracket anywhere in `parked_run` — a class with
/// no destructor registers nothing, which is what keeps the rewind a bare store.
#[test]
fn test_arena_object_plain_class_bumps_without_allocator_or_finalizer() {
    let source = plain_program(&plain_main(SHORT_RUN));
    let ir = raw_ir_of(&source, "am_obj_plain_ir", OptLevel::O0);
    let body = function_body(&ir, "parked_run");
    assert!(
        bumps_the_arena(body) && arena_marks(body) >= 1,
        "objects parked in an outer local are bumped and the frame rewinds:\n{body}"
    );
    assert!(
        !allocates(body) && !releases(body),
        "an arena object reaches the allocator for neither storage nor release:\n{body}"
    );
    for entry in [
        symbol::ARENA_FINALIZERS_LEN,
        symbol::ARENA_PUSH_FINALIZER,
        symbol::ARENA_RUN_FINALIZERS_TO,
    ] {
        assert!(
            !body.contains(entry),
            "a class with nothing to run registers nothing, but `{entry}` appears:\n{body}"
        );
    }
}

/// The calls of the flat pair: `parked_run(10)` answers `0 + ... + 9 = 45`.
const FLAT_LOW_CALLS: u64 = 16;
const FLAT_HIGH_CALLS: u64 = 160;
const FLAT_RUN_LENGTH: u64 = 10;
const FLAT_RUN_SUM: u64 = 45;

fn flat_main(repeats: u64) -> String {
    let want = repeats * FLAT_RUN_SUM;
    format!(
        "
fn main() : i32 {{
    let mut acc : i64 = 0;
    let mut r : i64 = 0;
    while (r < {repeats}) {{
        acc = acc + parked_run({FLAT_RUN_LENGTH});
        r = r + 1;
    }}
    if (acc != {want}) {{ return 1; }}
    return 0;
}}
"
    )
}

/// A function that bumps objects is called again and again: its rewind hands the
/// storage back, so ten times the calls leave the allocation tally where it was.
/// Objects on the allocator would add one per node per call.
#[test]
fn test_arena_object_repeated_calls_leave_the_allocation_tally_flat() {
    let (low_allocs, low_frees) = tally_at(
        &plain_program(&flat_main(FLAT_LOW_CALLS)),
        "am_obj_flat_low",
        OptLevel::O0,
    );
    let (high_allocs, high_frees) = tally_at(
        &plain_program(&flat_main(FLAT_HIGH_CALLS)),
        "am_obj_flat_high",
        OptLevel::O0,
    );
    assert_eq!(low_allocs, low_frees, "the short run balances");
    assert_eq!(high_allocs, high_frees, "the long run balances");
    assert_eq!(
        low_allocs, high_allocs,
        "{FLAT_HIGH_CALLS} calls allocate what {FLAT_LOW_CALLS} calls do: the nodes are not the allocator's"
    );
}

/// A value computed in round `k` must be intact in round `k + 1`: `cur.b` is the
/// running total, checked against the triangular number each round, and `prev.b`
/// is what the next round extends. `n = 200` ends at `200 * 201 / 2 = 20100`;
/// a round that read recycled storage answers `-1` or a wrong total.
#[test]
fn test_arena_object_round_values_are_not_corrupted_by_the_next_round() {
    const SOURCE: &str = r#"
class Cell {
    pub(file) a : i64;
    pub(file) b : i64;

    constructor(a : i64, b : i64) {
        self.a = a;
        self.b = b;
    }
}

@inline(never)
fn chain(n : i64) : i64 {
    let mut prev : Cell = new Cell(0, 0);
    let mut i : i64 = 1;
    while (i <= n) {
        let cur : Cell = new Cell(i, prev.b + i);
        if (cur.b != i * (i + 1) / 2) { return -1; }
        if (cur.a != i) { return -2; }
        prev = cur;
        i = i + 1;
    }
    return prev.b;
}

fn main() : i32 {
    if (chain(200) != 20100) { return 1; }
    return 0;
}
"#;
    assert_balanced_run("am_obj_round_values", SOURCE);
}

/// Objects of different sizes and alignments bumped one after the other: a
/// four-byte `Small` leaves the cursor unaligned for the `Big` that follows, whose
/// `i64` needs the round-up, and a one-byte field trails it. Every field reads
/// back.
///
/// Rounds `i = 1..=5` read the previous pair, adding `s.a + b.b + b.c`:
/// `1 + 2 + 3 = 6`, then `1 + 2 + 1 = 4`, `2 + 4 + 2 = 8`, `3 + 6 + 3 = 12`,
/// `4 + 8 + 4 = 16`: `46`. The last pair is `Small(5)` and `Big(10, 5)`:
/// `46 + 5 + 10 = 61`.
#[test]
fn test_arena_object_mixed_sizes_and_alignments_read_back_every_field() {
    const SOURCE: &str = r#"
class Small {
    pub(file) a : i32;

    constructor(v : i32) {
        self.a = v;
    }
}

class Big {
    pub(file) b : i64;
    pub(file) c : i8;

    constructor(v : i64, c : i8) {
        self.b = v;
        self.c = c;
    }
}

@inline(never)
fn interleave_pairs(n : i64) : i64 {
    let mut s : Small = new Small(1);
    let mut b : Big = new Big(2, 3 as i8);
    let mut acc : i64 = 0;
    let mut i : i64 = 1;
    while (i <= n) {
        acc = acc + (s.a as i64) + b.b + (b.c as i64);
        s = new Small(i as i32);
        b = new Big(i * 2, (i % 100) as i8);
        i = i + 1;
    }
    return acc + (s.a as i64) + b.b;
}

fn main() : i32 {
    if (interleave_pairs(5) != 61) { return 1; }
    return 0;
}
"#;
    assert_balanced_run("am_obj_mixed_sizes", SOURCE);
    let ir = raw_ir_of(SOURCE, "am_obj_mixed_sizes_ir", OptLevel::O0);
    let body = function_body(&ir, "interleave_pairs");
    assert!(
        bumps_the_arena(body) && !allocates(body),
        "both classes are parked in outer locals and live in the arena:\n{body}"
    );
}

/// A class with a destructor registers one finalizer per allocation site: the
/// declaration's value and the loop's store are two sites, so two pushes, one
/// read of the watermark and one drain, and the arena object is never freed.
#[test]
fn test_arena_object_with_a_destructor_registers_one_finalizer_per_site() {
    const SOURCE: &str = r#"
class Probe {
    pub(file) id : i64;

    constructor(v : i64) {
        self.id = v;
    }
    drop() {
        println(self.id);
    }
}

@inline(never)
fn probe_run(n : i64) : i64 {
    let mut prev : Probe = new Probe(10);
    let mut acc : i64 = 0;
    let mut i : i64 = 1;
    while (i <= n) {
        acc = acc + prev.id;
        prev = new Probe(10 + i);
        i = i + 1;
    }
    return acc;
}

fn main() : i32 {
    if (probe_run(3) != 33) { return 1; }
    return 0;
}
"#;
    let ir = raw_ir_of(SOURCE, "am_obj_finalizer_sites_ir", OptLevel::O0);
    let body = function_body(&ir, "probe_run");
    let push = format!("call void @{}(", symbol::ARENA_PUSH_FINALIZER);
    assert_eq!(
        body.matches(&push).count(),
        2,
        "the declaration and the store each register their object:\n{body}"
    );
    assert!(
        calls(body, symbol::ARENA_FINALIZERS_LEN) && calls(body, symbol::ARENA_RUN_FINALIZERS_TO),
        "the scope reads its watermark and drains to it before rewinding:\n{body}"
    );
    assert!(
        !allocates(body) && !releases(body),
        "an arena object is reclaimed by the rewind, never freed:\n{body}"
    );
}
