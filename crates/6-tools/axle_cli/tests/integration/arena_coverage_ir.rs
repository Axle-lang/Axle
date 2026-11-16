//! IR coverage of where a run-time-sized buffer lands, one function per shape:
//! the frame-bounded shapes are bumped in the arena and rewound, a constant
//! small buffer is a frame slot, and every buffer that outlives or leaves the
//! frame stays on the libc allocator.
//!
//! The arena half asserts the *whole* absence of the allocator in the function
//! (no `malloc`, `calloc`, `free`) and the presence of the slow-path refill and
//! the rewind, so a placement that quietly regresses to the allocator turns the
//! test red even when the program still computes the right number. The control
//! half is the non-vacuity half: a buffer handed to a name that outlives the
//! frame would dangle if it were bumped, so each control must reach the
//! allocator and never the arena; a guard that only looked at the arena shapes
//! would pass on a compiler that stopped placing anything in the arena.
//!
//! Every program checks its own result and is built and run counted, so a
//! placement that is right in the IR and wrong at run time fails too. Buffers
//! declared in a loop are not asserted here: their placement is held where the
//! loop analysis is.

use axle_codegen::{labels, OptLevel};
use axle_common::abi::symbol;

use super::arena_matrix_support::{assert_balanced_run, calls, raw_ir_of};
use super::support::function_body;

/// The level the placement is read at: after codegen, before the LLVM pass
/// pipeline can fold an emitted bump or allocator call away.
const IR_LEVEL: OptLevel = OptLevel::O1;

/// The function every program places its buffer in.
const SUBJECT: &str = "f";

/// The allocator entries a buffer served by the arena or the frame must not
/// reach.
const ALLOCATOR_CALLS: [&str; 3] = [symbol::MALLOC, symbol::CALLOC, symbol::FREE];

/// The allocator entries that serve a buffer the arena may not hold.
const ALLOCATING_CALLS: [&str; 2] = [symbol::MALLOC, symbol::CALLOC];

/// The seed most programs use: large enough that the size is not a small
/// constant, small enough to run.
pub(super) const SEED: i64 = 99;

/// Two callees that read a buffer and answer a number, so neither can keep it.
const READERS: &str = r#"
@inline(never)
fn total(xs : i64[]) : i64 {
    let mut s : i64 = 0; let mut i : i64 = 0;
    while (i < xs.length) { s = s + xs[i]; i = i + 1; }
    return s;
}
@inline(never)
fn first(xs : i64[]) : i64 { return xs[0]; }
"#;

/// Where the subject function's buffer must be placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Placement {
    /// Bumped from the arena, rewound at exit, the allocator never reached.
    Arena,
    /// A slot of the frame: neither the arena nor the allocator.
    Frame,
    /// Served by the allocator and never by the arena.
    Allocator,
}

/// One program and the placement its subject function must show.
pub(super) struct Shape {
    /// Names the scratch files.
    pub(super) tag: &'static str,
    /// Declarations placed before the subject.
    pub(super) prelude: &'static str,
    /// The subject function `f` and what it needs beside it.
    pub(super) program: &'static str,
    /// What `main` seeds `n` with, beside the process argument count that keeps
    /// the size unknown at compile time.
    pub(super) seed: i64,
    /// The statements of `main` that compare `f`'s answer with the expected one
    /// and `return 1` when they differ.
    pub(super) check: &'static str,
    /// Where the buffer must land.
    pub(super) placement: Placement,
}

impl Shape {
    /// The fields most programs share, for struct-update.
    pub(super) const STANDARD: Shape = Shape {
        tag: "",
        prelude: "",
        program: "",
        seed: SEED,
        check: "",
        placement: Placement::Arena,
    };

    /// The whole program: the subject, then a `main` that holds it to its check.
    fn source(&self) -> String {
        let Shape {
            prelude,
            program,
            seed,
            check,
            ..
        } = self;
        format!(
            "use std::sys::process::argc;\n{prelude}{program}\nfn main() : i32 {{\n    \
             let n : i64 = {seed} + (argc() as i64);\n    {check}\n    return 0;\n}}\n"
        )
    }

    /// Hold the function's IR to the placement, then run the program counted.
    pub(super) fn assert_placed_and_sound(&self) {
        let source = self.source();
        let ir = raw_ir_of(&source, self.tag, IR_LEVEL);
        let body = function_body(&ir, SUBJECT);
        match self.placement {
            Placement::Arena => self.assert_arena(body),
            Placement::Frame => self.assert_frame(body),
            Placement::Allocator => self.assert_allocator(body),
        }
        assert_balanced_run(self.tag, &source);
    }

    /// Fail with the subject's IR unless `holds`.
    fn require(&self, holds: bool, reason: &str, body: &str) {
        assert!(
            holds,
            "{}: `{SUBJECT}` {reason}:
{body}",
            self.tag
        );
    }

    fn assert_arena(&self, body: &str) {
        for allocator in ALLOCATOR_CALLS {
            let reason = format!("reaches `{allocator}` for a buffer its rewind reclaims");
            self.require(!calls(body, allocator), &reason, body);
        }
        let refill = calls(body, symbol::ARENA_ALLOC_SLOW);
        self.require(
            refill,
            "bumps the arena, so it carries the refill path",
            body,
        );
        let rewind = calls(body, symbol::ARENA_RESET_TO_MARK);
        self.require(
            rewind,
            "bumps the arena, so it rewinds to its mark at exit",
            body,
        );
    }

    fn assert_frame(&self, body: &str) {
        for allocator in ALLOCATOR_CALLS {
            let reason = format!("reaches `{allocator}` for a constant-size buffer");
            self.require(!calls(body, allocator), &reason, body);
        }
        let refill = calls(body, symbol::ARENA_ALLOC_SLOW);
        self.require(!refill, "needs no refill for a frame slot", body);
        let slot = body.lines().any(|line| {
            line.contains(labels::LL_FRAME_ARRAY_REGION) && line.contains(" = alloca ")
        });
        self.require(slot, "holds a constant-size buffer in a frame slot", body);
    }

    fn assert_allocator(&self, body: &str) {
        let served = ALLOCATING_CALLS.iter().any(|callee| calls(body, callee));
        self.require(
            served,
            "hands its buffer to a name that outlives the frame, so it stays on the allocator",
            body,
        );
        let refill = calls(body, symbol::ARENA_ALLOC_SLOW);
        self.require(!refill, "must not place that buffer in the arena", body);
    }
}

#[test]
fn test_arena_coverage_scratch_lent_to_two_readers_is_bumped_and_rewound() {
    Shape {
        tag: "ac_two_readers",
        prelude: READERS,
        program: "
@inline(never)
fn f(n : i64) : i64 {
    let mut buf : i64[] = new i64[n];
    buf[0] = n;
    return total(buf) + first(buf);
}",
        check: "if (f(n) != 2 * n) { return 1; }",
        placement: Placement::Arena,
        ..Shape::STANDARD
    }
    .assert_placed_and_sound();
}

#[test]
fn test_arena_coverage_scratch_filled_then_summed_is_bumped_and_rewound() {
    Shape {
        tag: "ac_fill_sum",
        program: "
@inline(never)
fn f(n : i64) : i64 {
    let mut b : i64[] = new i64[n];
    let mut i : i64 = 0;
    while (i < n) { b[i] = i; i = i + 1; }
    let mut s : i64 = 0;
    i = 0;
    while (i < n) { s = s + b[i]; i = i + 1; }
    return s;
}",
        check: "if (f(n) != n * (n - 1) / 2) { return 1; }",
        placement: Placement::Arena,
        ..Shape::STANDARD
    }
    .assert_placed_and_sound();
}

#[test]
fn test_arena_coverage_recursive_scratch_rewinds_at_every_level() {
    Shape {
        tag: "ac_recursion",
        program: "
@inline(never)
fn f(depth : i64) : i64 {
    if (depth == 0) { return 0; }
    let mut b : i64[] = new i64[8 + depth];
    b[0] = depth;
    return b[0] + f(depth - 1);
}",
        seed: 20,
        check: "if (f(n) != n * (n + 1) / 2) { return 1; }",
        placement: Placement::Arena,
        ..Shape::STANDARD
    }
    .assert_placed_and_sound();
}

#[test]
fn test_arena_coverage_helper_called_in_a_loop_rewinds_per_call() {
    Shape {
        tag: "ac_helper_loop",
        program: "
@inline(never)
fn f(n : i64) : i64 {
    let mut b : i64[] = new i64[n];
    b[0] = n;
    return b[0] + b.length;
}
@inline(never)
fn drive(n : i64) : i64 {
    let mut t : i64 = 0; let mut i : i64 = 0;
    while (i < n) { t = t + f(i % 32 + 1); i = i + 1; }
    return t;
}",
        seed: 999,
        check: "let mut want : i64 = 0; let mut i : i64 = 0;
    while (i < n) { want = want + 2 * (i % 32 + 1); i = i + 1; }
    if (drive(n) != want) { return 1; }",
        placement: Placement::Arena,
        ..Shape::STANDARD
    }
    .assert_placed_and_sound();
}

#[test]
fn test_arena_coverage_constant_past_the_stack_cap_is_bumped() {
    Shape {
        tag: "ac_const_past_cap",
        program: "
@inline(never)
fn f(n : i64) : i64 {
    let mut b : i64[] = new i64[10000];
    b[0] = n;
    return b[0] + b[9999];
}",
        check: "if (f(n) != n) { return 1; }",
        placement: Placement::Arena,
        ..Shape::STANDARD
    }
    .assert_placed_and_sound();
}

#[test]
fn test_arena_coverage_method_borrowing_the_array_is_bumped() {
    Shape {
        tag: "ac_method_borrow",
        prelude: "
class Acc {
    pub k : i64;
    constructor(k : i64) { self.k = k; }
    pub fn sum(self, xs : i64[]) : i64 {
        let mut s : i64 = 0; let mut i : i64 = 0;
        while (i < xs.length) { s = s + xs[i] * self.k; i = i + 1; }
        return s;
    }
}",
        program: "
@inline(never)
fn f(n : i64) : i64 {
    let a : Acc = new Acc(2);
    let mut b : i64[] = new i64[n];
    b[0] = 1;
    return a.sum(b);
}",
        check: "if (f(n) != 2) { return 1; }",
        placement: Placement::Arena,
        ..Shape::STANDARD
    }
    .assert_placed_and_sound();
}

#[test]
fn test_arena_coverage_constant_small_buffer_is_a_frame_slot() {
    Shape {
        tag: "ac_const_small",
        prelude: READERS,
        program: "
@inline(never)
fn f(n : i64) : i64 {
    let mut buf : i64[] = new i64[8];
    buf[0] = n;
    return total(buf);
}",
        check: "if (f(n) != n) { return 1; }",
        placement: Placement::Frame,
        ..Shape::STANDARD
    }
    .assert_placed_and_sound();
}
