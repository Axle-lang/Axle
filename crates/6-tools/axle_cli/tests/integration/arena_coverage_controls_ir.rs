//! The controls of the arena placement coverage: a run-time-sized buffer that
//! outlives or leaves its frame (returned, owned by a callee, rebound in a loop,
//! of owning elements, spawned, stored in a field, passed through a callee,
//! of strings) stays on the libc allocator and never reaches the arena.
//!
//! A buffer bumped in the arena would dangle once the frame rewinds, so each
//! control is what keeps the arena half of the placement coverage honest: a
//! compiler that bumped everything would pass the arena half and fail these,
//! while one that bumped nothing would fail the arena half and pass these.

use super::arena_coverage_ir::{Placement, Shape};

#[test]
fn test_arena_coverage_returned_buffer_stays_on_the_allocator() {
    Shape {
        tag: "ac_returned",
        program: "
@inline(never)
fn f(n : i64) : i64[] {
    let mut b : i64[] = new i64[n];
    b[0] = n;
    return b;
}",
        check: "let r : i64[] = f(n); if (r[0] != n) { return 1; }",
        placement: Placement::Allocator,
        ..Shape::STANDARD
    }
    .assert_placed_and_sound();
}

#[test]
fn test_arena_coverage_buffer_owned_by_the_callee_stays_on_the_allocator() {
    Shape {
        tag: "ac_own_callee",
        prelude: "
@inline(never)
fn give(own xs : i64[]) : i64 { return xs[0]; }",
        program: "
@inline(never)
fn f(n : i64) : i64 {
    let mut b : i64[] = new i64[n];
    b[0] = n;
    return give(b);
}",
        check: "if (f(n) != n) { return 1; }",
        placement: Placement::Allocator,
        ..Shape::STANDARD
    }
    .assert_placed_and_sound();
}

#[test]
fn test_arena_coverage_buffer_rebound_in_a_loop_stays_on_the_allocator() {
    Shape {
        tag: "ac_rebound_loop",
        program: "
@inline(never)
fn f(n : i64) : i64 {
    let mut b : i64[] = new i64[n];
    let mut i : i64 = 0;
    while (i < 4) { b = new i64[n + i]; b[0] = i; i = i + 1; }
    return b[0];
}",
        check: "if (f(n) != 3) { return 1; }",
        placement: Placement::Allocator,
        ..Shape::STANDARD
    }
    .assert_placed_and_sound();
}

#[test]
fn test_arena_coverage_array_of_owning_elements_stays_on_the_allocator() {
    Shape {
        tag: "ac_owning_elements",
        prelude: "
class Wrap {
    pub v : i64;
    constructor(x : i64) { self.v = x; }
}",
        program: "
@inline(never)
fn f(n : i64) : i64 {
    let mut ws : Wrap[] = new Wrap[n];
    ws[0] = new Wrap(7);
    return ws[0].v;
}",
        seed: 9,
        check: "if (f(n) != 7) { return 1; }",
        placement: Placement::Allocator,
        ..Shape::STANDARD
    }
    .assert_placed_and_sound();
}

#[test]
fn test_arena_coverage_buffer_handed_to_a_spawn_stays_on_the_allocator() {
    Shape {
        tag: "ac_spawned",
        prelude: "
@inline(never)
fn work(xs : i64[]) : i64 { return xs[0]; }",
        program: "
@inline(never)
fn f(n : i64) : i64 {
    let mut b : i64[] = new i64[n];
    b[0] = n;
    let t = spawn work(b);
    return await t;
}",
        check: "if (f(n) != n) { return 1; }",
        placement: Placement::Allocator,
        ..Shape::STANDARD
    }
    .assert_placed_and_sound();
}

#[test]
fn test_arena_coverage_buffer_stored_in_a_field_stays_on_the_allocator() {
    Shape {
        tag: "ac_in_field",
        prelude: "
class Box {
    pub data : i64[];
    constructor(d : i64[]) { self.data = d; }
}",
        program: "
@inline(never)
fn f(n : i64) : i64 {
    let mut buf : i64[] = new i64[n];
    let b : Box = new Box(buf);
    return b.data.length;
}",
        check: "if (f(n) != n) { return 1; }",
        placement: Placement::Allocator,
        ..Shape::STANDARD
    }
    .assert_placed_and_sound();
}

#[test]
fn test_arena_coverage_buffer_returned_through_a_callee_stays_on_the_allocator() {
    Shape {
        tag: "ac_via_callee",
        prelude: "
@inline(never)
fn same(xs : i64[]) : i64[] { return xs; }",
        program: "
@inline(never)
fn f(n : i64) : i64 {
    let mut b : i64[] = new i64[n];
    b[0] = n;
    let c : i64[] = same(b);
    return c[0];
}",
        check: "if (f(n) != n) { return 1; }",
        placement: Placement::Allocator,
        ..Shape::STANDARD
    }
    .assert_placed_and_sound();
}

#[test]
fn test_arena_coverage_array_of_strings_stays_on_the_allocator() {
    Shape {
        tag: "ac_string_elements",
        program: "
@inline(never)
fn f(n : i64) : i64 {
    let mut b : string[] = new string[n];
    b[0] = \"x\";
    return b.length;
}",
        seed: 9,
        check: "if (f(n) != n) { return 1; }",
        placement: Placement::Allocator,
        ..Shape::STANDARD
    }
    .assert_placed_and_sound();
}
