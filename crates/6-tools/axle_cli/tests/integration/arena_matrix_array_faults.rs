//! The arena matrix, scalar buffers under faults: a count that is refused, an
//! exception that unwinds through a frame holding a bump, and a closure built
//! where a bump was taken.
//!
//! A refusal and an unwind are the exits the nominal path never takes, and each
//! has its own rewind: the abort of a negative count happens before any storage
//! is handed out, while a throw leaves through the cleanup chain that rewinds the
//! frame, and a catch inside the frame must find the buffer still live.

use axle_codegen::OptLevel;
use axle_common::abi::ARRAY_ALLOC_COUNT_NEGATIVE_MSG;

use super::alloc_stats::{build_source_and_run_at, AllocCounter};
use super::arena_matrix_support::{
    assert_arena_array, assert_arena_array_beside_an_exception, assert_balanced_run, assert_runs,
    ABORT_EXIT_CODE,
};

/// Run `source` at `O0` and `O2` and require the count guard's abort: the exit
/// code every runtime abort shares, and the message that tells this guard from
/// the size-overflow and out-of-memory aborts.
fn assert_aborts_on_a_negative_count(tag: &str, source: &str) {
    for level in [OptLevel::O0, OptLevel::O2] {
        let (code, stderr) = build_source_and_run_at(source, AllocCounter::Uncounted, tag, level);
        assert_eq!(
            code,
            Some(ABORT_EXIT_CODE),
            "{tag}: a negative count must abort at {level:?}\n{stderr}"
        );
        assert!(
            stderr.contains(ARRAY_ALLOC_COUNT_NEGATIVE_MSG),
            "{tag}: the abort must name the count guard at {level:?}\n{stderr}"
        );
    }
}

/// An arena buffer keeps the guard a heap buffer has: a count below zero aborts
/// at the allocation instead of bumping a size the unsigned product turned into
/// an enormous request. The IR half proves the buffer is the arena's, so the
/// abort read is the arena path's and not the allocator's.
#[test]
fn test_arena_array_negative_runtime_count_aborts_with_the_count_message() {
    const SOURCE: &str = r#"
@inline(never)
fn refused(n : i64) : i64 {
    let mut buf : i64[] = new i64[n];
    buf[0] = 1;
    return buf[0];
}

fn main() : i32 {
    let negative : i64 = -1000;
    return refused(negative) as i32;
}
"#;
    assert_arena_array("am_negative_i64_ir", SOURCE, "refused");
    assert_aborts_on_a_negative_count("am_negative_i64", SOURCE);
}

/// The one-byte element is the shape where the byte-size product has no multiply
/// to overflow, so only the sign guard stands between a negative count and a
/// request of `count + header` taken unsigned.
#[test]
fn test_arena_array_negative_byte_count_aborts_with_the_count_message() {
    const SOURCE: &str = r#"
@inline(never)
fn refused_bytes(n : i64) : i64 {
    let mut buf : u8[] = new u8[n];
    buf[0] = 1;
    return buf[0] as i64;
}

fn main() : i32 {
    let negative : i64 = -1000;
    return refused_bytes(negative) as i32;
}
"#;
    assert_arena_array("am_negative_u8_ir", SOURCE, "refused_bytes");
    assert_aborts_on_a_negative_count("am_negative_u8", SOURCE);
}

/// A throw caught inside the loop must leave the scratch live for the next
/// round: the rewind belongs to the function's exit, and the handler reads the
/// same buffer the protected block did.
///
/// `buf[j] = j + 1`, so `buf[2] = 3` and `buf[3] = 4`. `check(r)` throws when
/// `r % 3 == 0`. Rounds `0..9`: the throws (`r = 0, 3, 6`) add `4` each, `12`;
/// the others add `r + 3`: `(1 + 2 + 4 + 5 + 7 + 8) + 6 * 3 = 27 + 18 = 45`.
/// Total `57`.
#[test]
fn test_arena_array_catch_inside_the_loop_reads_the_live_scratch() {
    const SOURCE: &str = r#"
exception Boom : RuntimeException {
    constructor(m : string) { super(m); }
}

@inline(never)
fn check(v : i64) : i64 ! Boom {
    if (v % 3 == 0) { throw Boom("x"); }
    return v;
}

@inline(never)
fn tolerant_total(n : i64, rounds : i64) : i64 {
    let mut buf : i64[] = new i64[n];
    let mut j : i64 = 0;
    while (j < n) {
        buf[j] = j + 1;
        j = j + 1;
    }
    let mut total : i64 = 0;
    let mut r : i64 = 0;
    while (r < rounds) {
        try {
            let c : i64 = check(r);
            total = total + c + buf[2];
        } catch e : Boom {
            total = total + buf[3];
        }
        r = r + 1;
    }
    return total;
}

fn main() : i32 {
    if (tolerant_total(8, 9) != 57) { return 1; }
    return 0;
}
"#;
    assert_balanced_run("am_catch_in_loop", SOURCE);
    assert_arena_array_beside_an_exception("am_catch_in_loop_ir", SOURCE, "tolerant_total");
}

/// A callee that throws while it holds scratch is unwound through its rewind: the
/// caller catches, and the calls after it bump from the position the callee
/// inherited and read their own data.
///
/// `risky_scratch(8, r % 2)` answers `7` when it returns and throws when
/// `r % 2 == 1`. Over `r` in `0..6`: three answers of `7` and three handled
/// throws of `100`, so `21 + 300 = 321`.
#[test]
fn test_arena_array_throwing_callee_is_rewound_and_later_calls_stay_correct() {
    const SOURCE: &str = r#"
exception Boom : RuntimeException {
    constructor(m : string) { super(m); }
}

@inline(never)
fn risky_scratch(n : i64, fail : i64) : i64 ! Boom {
    let mut buf : i64[] = new i64[n];
    let mut i : i64 = 0;
    while (i < n) {
        buf[i] = i;
        i = i + 1;
    }
    if (fail == 1) { throw Boom("x"); }
    return buf[n - 1];
}

fn main() : i32 {
    let mut acc : i64 = 0;
    let mut r : i64 = 0;
    while (r < 6) {
        try {
            acc = acc + risky_scratch(8, r % 2);
        } catch e : Boom {
            acc = acc + 100;
        }
        r = r + 1;
    }
    if (acc != 321) { return 1; }
    return 0;
}
"#;
    assert_balanced_run("am_throwing_callee", SOURCE);
    assert_arena_array_beside_an_exception("am_throwing_callee_ir", SOURCE, "risky_scratch");
}

/// A closure built where a scratch buffer was bumped, called after the frame
/// rewound, reads values it captured by copy: nothing of it points into the
/// arena. `churn` fills the same bytes with `-1` in between, so a capture that
/// dangled reads the marker instead.
///
/// `make_reader(12)` captures the total `1 + ... + 12 = 78` twice, once through a
/// shared cell: `156`. `make_adder(6)` captures `first = 1`, `last = 6` and a
/// local's `7`: `add(10) = 10 + 1 + 6 + 7 = 24`.
#[test]
fn test_arena_array_closure_captures_survive_the_rewind_of_their_frame() {
    const SOURCE: &str = r#"
class Cell {
    pub(file) v : i64;

    constructor(v : i64) {
        self.v = v;
    }
}

@inline(never)
fn make_reader(n : i64) : () => i64 {
    let mut scratch : i64[] = new i64[n];
    let mut i : i64 = 0;
    let mut acc : i64 = 0;
    while (i < n) {
        scratch[i] = i + 1;
        acc = acc + scratch[i];
        i = i + 1;
    }
    let total : i64 = acc;
    let cell : Shared<Cell> = share new Cell(total);
    return () => cell.v + total;
}

@inline(never)
fn make_adder(n : i64) : (i64) => i64 {
    let mut scratch : i64[] = new i64[n];
    scratch[0] = 1;
    scratch[n - 1] = n;
    let first : i64 = scratch[0];
    let last : i64 = scratch[n - 1];
    let local : Cell = new Cell(7);
    let seven : i64 = local.v;
    return (x : i64) => x + first + last + seven;
}

@inline(never)
fn churn(n : i64) : i64 {
    let mut junk : i64[] = new i64[n];
    let mut i : i64 = 0;
    while (i < n) {
        junk[i] = -1;
        i = i + 1;
    }
    return junk[n - 1];
}

fn main() : i32 {
    let read : () => i64 = make_reader(12);
    let add : (i64) => i64 = make_adder(6);
    if (churn(64) != -1) { return 1; }
    if (read() != 156) { return 2; }
    if (read() != 156) { return 3; }
    if (add(10) != 24) { return 4; }
    return 0;
}
"#;
    assert_runs("am_closure_captures", SOURCE);
}
