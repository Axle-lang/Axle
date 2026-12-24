//! The reassignment matrix, counted — `a = c` moves ONE name.
//!
//! `let b = a` and `a = c` look alike and are opposites. The declaration makes
//! one storage out of two names, and collapsing them is what keeps the buffer
//! from being freed twice. The store collapses nothing: the buffer `a` held
//! still exists, `b` still reaches it, and it still owes exactly one release.
//!
//! An allocation and a release are a couple, so each case below is read twice:
//!
//! * **`frees <= allocs`** — asserted everywhere. More releases than
//!   allocations is a double free by arithmetic, and the ones that reach the
//!   allocator are caught by it (the process aborts, and the `EXPECTED_EXIT`
//!   samples under `tests/samples/compile_pass/memory/realias_*.axle` are the
//!   half that sees that). The ones that do not — a buffer released twice
//!   through two different plans, a refcount lowered twice — are only visible
//!   here.
//! * **`frees == allocs`** — asserted where exactly-once is provable from the
//!   source. Where it is not, the case says so and asserts the floor instead:
//!   a leak is the direction to be wrong in, and a case that pinned a leak as
//!   an equality would go red the day it is recovered.
//!
//! The counter is the only guard a leak has. A missing release changes no
//! answer and crashes nothing, so the sample corpus passes over it without a
//! word; that is why this file counts rather than asserting exit codes, which
//! the samples already do.

use axle_codegen::OptLevel;

use super::alloc_stats::{tally, tally_at};

/// Assert a case releases every buffer it allocates, exactly once.
///
/// `floor` is the non-vacuity half: a program that allocated nothing would
/// satisfy `frees == allocs` trivially, and a matrix of such cases would be
/// green for the wrong reason.
fn exactly_once(source: &str, tag: &str, floor: u64) {
    let (allocs, frees) = tally(source, tag);
    assert!(
        allocs >= floor,
        "{tag}: expected at least {floor} allocations, got {allocs} — the case allocated nothing to release"
    );
    assert_eq!(
        frees, allocs,
        "{tag}: {allocs} allocations against {frees} releases"
    );
}

/// Assert a case never releases more than it allocated, and name the shortfall
/// it is known to leak.
///
/// The cases that reach here abandon a buffer no surviving name reaches, which
/// no mechanism can attribute — stated as a bound rather than an equality so
/// the day one is recovered this reads as an improvement and not a failure.
///
/// Counted at `O2`, the level a user builds at; [`never_twice_at`] names the
/// level for a case whose subject is the release plan itself.
fn never_twice(source: &str, tag: &str, floor: u64) {
    never_twice_at(source, tag, floor, OptLevel::O2)
}

/// [`never_twice`] at an explicit optimisation level.
///
/// A case that reads the release *plan* — what the compiler emitted, not what
/// the optimiser left of it — counts at `O0`. At `O2` LLVM reuses the block a
/// `free` returns for the next `malloc` of the same size, so a buffer the
/// compiler emitted is absent from the tally and the floor would be measuring
/// the optimiser.
fn never_twice_at(source: &str, tag: &str, floor: u64, opt_level: OptLevel) {
    let (allocs, frees) = tally_at(source, tag, opt_level);
    assert!(
        allocs >= floor,
        "{tag}: expected at least {floor} allocations, got {allocs}"
    );
    assert!(
        frees <= allocs,
        "{tag}: {frees} releases against {allocs} allocations — a buffer went back twice"
    );
}

/// The shape the whole matrix turns on: `b` still holds the old buffer's
/// address, so the release `a` was carrying passes to `b` rather than
/// travelling with `a` onto `c`'s storage.
#[test]
fn test_realias_hands_the_release_to_the_surviving_name() {
    exactly_once(
        r#"
fn main() : i32 {
    var a = new i64[4];
    a[0] = 1;
    var b = a;
    var c = new i64[4];
    c[0] = 2;
    a = c;
    if (b[0] != 1) { return 1; }
    if (a[0] != 2) { return 2; }
    return 0;
}
"#,
        "realias_alias",
        2,
    );
}

/// Three names, the first reassigned: the release passes to one of the two
/// left, never to both.
#[test]
fn test_realias_alias_chain_releases_each_buffer_once() {
    exactly_once(
        r#"
fn main() : i32 {
    var a = new i64[4];
    a[0] = 1;
    var b = a;
    let d = b;
    var c = new i64[4];
    c[0] = 2;
    a = c;
    if (b[0] != 1 || d[0] != 1 || a[0] != 2) { return 1; }
    return 0;
}
"#,
        "realias_chain",
        2,
    );
}

/// A store in a conditional branch. The branch's only statement is parked in
/// the block's *result*, which the statement walk never sees — so the name
/// moved in the machine and not in the ledger, and on the path that took the
/// branch two bindings named one buffer and each released it.
#[test]
fn test_realias_inside_a_branch_releases_each_buffer_once() {
    exactly_once(
        r#"
fn run(n : i32) : i32 {
    var a = new i64[4];
    a[0] = 1;
    var b = a;
    var c = new i64[4];
    c[0] = 2;
    if (n > 0) { a = c; }
    if (b[0] != 1) { return 1; }
    return 0;
}

fn main() : i32 {
    if (run(1) != 0) { return 1; }
    if (run(-1) != 0) { return 2; }
    return 0;
}
"#,
        "realias_branch",
        4,
    );
}

/// The same store in a loop body, where the alias is declared outside it. `a`
/// reads the last `c` after its block has ended, and `b` keeps the first buffer:
/// no exit of `c` knows whether `a` still reads it, so the turns' buffers leak
/// rather than being freed under `a`.
#[test]
fn test_realias_in_a_loop_never_frees_what_the_outer_name_reads() {
    never_twice_at(
        r#"
fn make(v : i32) : i64[] {
    var made = new i64[4];
    made[0] = v;
    return made;
}
fn main() : i32 {
    var a = make(7);
    var b = a;
    var k : i32 = 0;
    while (k < 50) {
        var c = make(k);
        a = c;
        k = k + 1;
    }
    let first = make(-1);
    let second = make(-1);
    if (b[0] != 7 || a[0] != 49) { return 1; }
    return (first[0] + second[0] + 2) as i32;
}
"#,
        "realias_loop",
        53,
        OptLevel::O0,
    );
}

/// The three-store swap: every buffer ends under a different name, and each is
/// still owed exactly one release.
#[test]
fn test_realias_swap_releases_both_buffers_once() {
    exactly_once(
        r#"
fn main() : i32 {
    var a = new i64[4];
    a[0] = 1;
    var b = new i64[4];
    b[0] = 2;
    var t = a;
    a = b;
    b = t;
    if (a[0] != 2 || b[0] != 1) { return 1; }
    return 0;
}
"#,
        "realias_swap",
        2,
    );
}

/// A rotation over three names: the shape where a release travelling with the
/// name doubles one buffer and loses another.
#[test]
fn test_realias_round_robin_releases_all_three_once() {
    exactly_once(
        r#"
fn main() : i32 {
    var a = new i64[4];
    a[0] = 1;
    var b = new i64[4];
    b[0] = 2;
    var c = new i64[4];
    c[0] = 3;
    var t = a;
    a = b;
    b = c;
    c = t;
    if (a[0] != 2 || b[0] != 3 || c[0] != 1) { return 1; }
    return 0;
}
"#,
        "realias_round_robin",
        3,
    );
}

/// A reassignment over an array whose elements are themselves buffers.
///
/// The outer buffer releases its inner ones only when the element proof shows
/// it is the one route to them, and `a = c` re-binds a name to storage that
/// proof never examined: neither outer array is proven, and the inner buffers
/// stay the author's to free. So they are freed here by hand, and the case is
/// then exact: six allocations, six releases, across a store that moves one of
/// the two outer names.
///
/// Both halves are load-bearing. The outer buffers must keep one releaser each
/// across the store, and the by-hand releases of the inner ones must survive it
/// — a store that carried the outer buffer's release onto the joined name would
/// free one outer buffer twice and, with it, hand the same element pointers
/// back to the allocator a second time.
#[test]
fn test_realias_array_of_arrays_releases_every_buffer_once() {
    exactly_once(
        r#"
fn main() : i32 {
    var a : i32[][] = new i32[][2];
    a[0] = new i32[4];
    a[1] = new i32[4];
    a[0][0] = 1;
    var b = a;
    var c : i32[][] = new i32[][2];
    c[0] = new i32[4];
    c[1] = new i32[4];
    c[0][0] = 2;
    a = c;
    if (b[0][0] != 1 || a[0][0] != 2) { return 1; }
    drop b[0];
    drop b[1];
    drop a[0];
    drop a[1];
    return 0;
}
"#,
        "realias_array_of_arrays",
        6,
    );
}

/// The same array of arrays with no reassignment and no hand release: every
/// slot is filled with a fresh buffer and only read or written through, so the
/// outer buffer is proven the one route to its inner ones and its teardown
/// releases them — three allocations, three releases.
#[test]
fn test_array_of_arrays_owned_by_its_outer_buffer_releases_every_inner_one() {
    exactly_once(
        r#"
fn main() : i32 {
    var a : i32[][] = new i32[][2];
    a[0] = new i32[4];
    a[1] = new i32[4];
    a[0][0] = 1;
    return a[0][0] - 1;
}
"#,
        "array_of_arrays_owned_by_its_outer",
        3,
    );
}

/// The author frees through the surviving name. That name must not also be
/// given a scope-exit release — and the other buffer still needs one.
#[test]
fn test_realias_with_a_hand_free_of_the_alias_releases_both_once() {
    exactly_once(
        r#"
fn main() : i32 {
    var a = new i64[4];
    a[0] = 1;
    var b = a;
    var c = new i64[4];
    c[0] = 2;
    a = c;
    if (b[0] != 1) { return 1; }
    drop b;
    if (a[0] != 2) { return 2; }
    return 0;
}
"#,
        "realias_hand_free_alias",
        2,
    );
}

/// A store then a break: the loop frame is popped on the break edge like any
/// other exit, and what `a` reads past it is not released there.
#[test]
fn test_realias_with_a_break_never_frees_what_the_outer_name_reads() {
    never_twice_at(
        r#"
fn make(v : i32) : i64[] {
    var made = new i64[4];
    made[0] = v;
    return made;
}
fn main() : i32 {
    var a = make(1);
    var b = a;
    var k : i32 = 0;
    while (k < 10) {
        var c = make(k);
        a = c;
        if (k == 3) { break; }
        k = k + 1;
    }
    let first = make(-1);
    let second = make(-1);
    if (b[0] != 1 || a[0] != 3) { return 1; }
    return (first[0] + second[0] + 2) as i32;
}
"#,
        "realias_break",
        7,
        OptLevel::O0,
    );
}

/// `drop a` releases whatever `a` holds when it runs — the second buffer — so
/// that buffer must not also be released at the scope exit. The first is
/// abandoned: `drop a` is written against the name, and the name has moved.
///
/// The bound rather than the equality, because the abandoned buffer has no
/// surviving name to attribute it to. Getting this one wrong the other way is
/// a double free of the second buffer, which the `frees <= allocs` bound is
/// exactly what catches.
///
/// Counted at `O0`: the case is about the release plan, and at `O2` the
/// optimiser reuses the block `drop a` returns for the next `malloc` of the
/// same size, so the abandoned buffer would not appear in the tally at all.
#[test]
fn test_realias_with_a_hand_free_of_the_moved_name_never_releases_twice() {
    never_twice_at(
        r#"
fn main() : i32 {
    var a = new i64[4];
    a[0] = 1;
    var c = new i64[4];
    c[0] = 2;
    a = c;
    if (a[0] != 2) { return 1; }
    drop a;
    return 0;
}
"#,
        "realias_hand_free_moved",
        2,
        OptLevel::O0,
    );
}

/// The `free` written *before* the store. The set of names released by hand is
/// read off the whole body, so the two orders cannot be told apart — and the
/// direction that is erred in is the leak.
///
/// Counted at `O0`: the case is about the release plan, and at `O2` the
/// optimiser reuses the block `drop a` returns for the next `malloc` of the
/// same size, so the second buffer would not appear in the tally and the floor
/// would be measuring the optimiser.
#[test]
fn test_realias_after_a_hand_free_never_releases_twice() {
    never_twice_at(
        r#"
fn main() : i32 {
    var a = new i64[4];
    a[0] = 1;
    drop a;
    var c = new i64[4];
    c[0] = 2;
    a = c;
    if (a[0] != 2) { return 1; }
    return 0;
}
"#,
        "realias_hand_free_first",
        2,
        OptLevel::O0,
    );
}

/// The single-owner control: nothing reaches the buffer the store leaves, so it
/// is abandoned and leaks. The case is here for the *other* buffer — it must be
/// released once — and to keep the abandonment from silently becoming a crash.
#[test]
fn test_realias_of_an_unaliased_name_never_releases_twice() {
    never_twice(
        r#"
fn main() : i32 {
    var a = new i64[4];
    a[0] = 1;
    var c = new i64[4];
    c[0] = 2;
    a = c;
    if (a[0] != 2) { return 1; }
    return 0;
}
"#,
        "realias_unaliased",
        2,
    );
}

/// An array literal built element by element: the value-position block that
/// lowers it binds the buffer, fills it, and **yields one of its own names**.
///
/// `a` therefore aliases a backing nothing ever stated an origin for — the
/// block's declarations are not walked — so the claim came back `Unproven` and
/// the buffer was released by nobody. Not a reassignment fault: this program
/// has no store in it, which is why it is the control the rest of the matrix
/// needed.
///
/// The bound, not the equality: the array's *elements* are a separate question
/// (`ArrayElementCleanup`), and this case is about the buffer that holds them.
#[test]
fn test_array_literal_of_objects_releases_its_buffer() {
    let (allocs, frees) = tally(
        r#"
class Item { pub(file) v : i32; constructor(x : i32) { self.v = x; } }

fn main() : i32 {
    var a : Item[] = [new Item(1), new Item(2)];
    if (a[0].v != 1 || a[1].v != 2) { return 1; }
    return 0;
}
"#,
        "array_literal_of_objects",
    );
    assert!(
        allocs >= 3,
        "the buffer and its two objects are three allocations, got {allocs}"
    );
    assert!(
        frees >= 1,
        "the array's own buffer must be released — {allocs} allocations against {frees} releases"
    );
    assert!(
        frees <= allocs,
        "and never more than were made: {frees} releases against {allocs} allocations"
    );
}

/// A concatenation allocates a new header-bearing buffer, and the binding it
/// initialises owns it.
///
/// `ArrayConcat` was absent from the fresh-allocation reading, so that binding
/// stated no origin and its claim came back `Unproven`: neither the buffer nor
/// the per-element refcount decrements at its teardown were ever emitted. Two
/// hundred turns of a loop make the shortfall a number rather than a rounding.
#[test]
fn test_array_concat_result_is_released_once_per_turn() {
    exactly_once(
        r#"
fn main() : i32 {
    var k : i32 = 0;
    while (k < 200) {
        var a : i32[] = new i32[4];
        var b : i32[] = [1, 2, 3];
        var c : i32[] = [ ...a, ...b ];
        if (c.length as i32 != 7) { return 1; }
        k = k + 1;
    }
    return 0;
}
"#,
        "array_concat_result",
        600,
    );
}

/// A temporary the body declares, over three turns.
#[test]
fn test_realias_swap_in_a_loop_body() {
    exactly_once(
        r#"
fn main() : i32 {
    var a = new i64[4];
    var b = new i64[4];
    a[0] = 1;
    b[0] = 2;
    for (k of 0..3) {
        let t = a;
        a = b;
        b = t;
    }
    if (a[0] != 2 || b[0] != 1) { return 1; }
    return 0;
}
"#,
        "realias_swap_in_a_loop_body",
        2,
    );
}

/// The path that skips the body releases what the names were declared with.
#[test]
fn test_realias_swap_in_a_loop_that_never_runs() {
    exactly_once(
        r#"
fn main() : i32 {
    var a = new i64[4];
    var b = new i64[4];
    a[0] = 1;
    b[0] = 2;
    for (k of 0..0) {
        let t = a;
        a = b;
        b = t;
    }
    if (a[0] != 1 || b[0] != 2) { return 1; }
    return 0;
}
"#,
        "realias_swap_in_a_loop_that_never_runs",
        2,
    );
}

/// The run is walked once and executed once per inner turn.
#[test]
fn test_realias_swap_in_nested_loops() {
    exactly_once(
        r#"
fn main() : i32 {
    var a = new i64[4];
    var b = new i64[4];
    a[0] = 1;
    b[0] = 2;
    for (i of 0..2) {
        for (k of 0..3) {
            let t = a;
            a = b;
            b = t;
        }
    }
    if (a[0] != 1 || b[0] != 2) { return 1; }
    return 0;
}
"#,
        "realias_swap_in_nested_loops",
        2,
    );
}

/// The second run starts from the names as the first left them.
#[test]
fn test_realias_swap_twice_in_one_body() {
    exactly_once(
        r#"
fn main() : i32 {
    var a = new i64[4];
    var b = new i64[4];
    a[0] = 1;
    b[0] = 2;
    for (k of 0..3) {
        let t = a;
        a = b;
        b = t;
        let u = a;
        a = b;
        b = u;
    }
    if (a[0] != 1 || b[0] != 2) { return 1; }
    return 0;
}
"#,
        "realias_swap_twice_in_one_body",
        2,
    );
}

/// An exit ahead of the run sees every owner holding one buffer.
#[test]
fn test_realias_swap_after_a_conditional_break() {
    exactly_once(
        r#"
fn main() : i32 {
    var a = new i64[4];
    var b = new i64[4];
    a[0] = 1;
    b[0] = 2;
    for (k of 0..5) {
        if (k == 3) { break; }
        let t = a;
        a = b;
        b = t;
    }
    if (a[0] != 2 || b[0] != 1) { return 1; }
    return 0;
}
"#,
        "realias_swap_after_a_conditional_break",
        2,
    );
}

/// So does an exit behind it.
#[test]
fn test_realias_swap_ahead_of_a_continue() {
    exactly_once(
        r#"
fn main() : i32 {
    var a = new i64[4];
    var b = new i64[4];
    a[0] = 1;
    b[0] = 2;
    var sum : i64 = 0;
    for (k of 0..4) {
        let t = a;
        a = b;
        b = t;
        if (k == 1) { continue; }
        sum = sum + a[0];
    }
    if (sum != 5) { return 1; }
    return 0;
}
"#,
        "realias_swap_ahead_of_a_continue",
        2,
    );
}

/// The buffers trade places with the objects in their slots. A re-bound array
/// keeps no proof about its slots, so the objects leak; each buffer goes back once.
#[test]
fn test_realias_swap_of_arrays_of_objects() {
    never_twice_at(
        r#"
class Cell {
    pub words : i64[];
    constructor(first : i64) {
        self.words = new i64[2];
        self.words[0] = first;
    }
}
fn main() : i32 {
    var a = new Cell[2];
    var b = new Cell[2];
    a[0] = new Cell(1);
    b[0] = new Cell(2);
    for (k of 0..3) {
        let t = a;
        a = b;
        b = t;
    }
    if (a[0].words[0] != 2 || b[0].words[0] != 1) { return 1; }
    return 0;
}
"#,
        "realias_swap_of_arrays_of_objects",
        2,
        OptLevel::O0,
    );
}

/// `a` and `b` share a buffer from the first turn: the displaced one leaks, and the shared one goes back once.
#[test]
fn test_realias_copy_in_a_loop_body() {
    never_twice_at(
        r#"
fn main() : i32 {
    var a = new i64[4];
    var b = new i64[4];
    a[0] = 1;
    b[0] = 2;
    for (k of 0..3) {
        let t = a;
        a = b;
    }
    if (a[0] != 2) { return 1; }
    return 0;
}
"#,
        "realias_copy_in_a_loop_body",
        2,
        OptLevel::O0,
    );
}

/// A statement between two stores of the run could leave the body there.
#[test]
fn test_realias_swap_broken_by_a_statement() {
    never_twice_at(
        r#"
fn main() : i32 {
    var a = new i64[4];
    var b = new i64[4];
    a[0] = 1;
    b[0] = 2;
    var sum : i64 = 0;
    for (k of 0..3) {
        let t = a;
        a = b;
        sum = sum + a[0];
        b = t;
    }
    if (sum != 5) { return 1; }
    return 0;
}
"#,
        "realias_swap_broken_by_a_statement",
        2,
        OptLevel::O0,
    );
}

/// The `break` leaves with both names on one buffer.
#[test]
fn test_realias_swap_left_halfway_by_a_break() {
    never_twice_at(
        r#"
fn main() : i32 {
    var a = new i64[4];
    var b = new i64[4];
    a[0] = 1;
    b[0] = 2;
    for (k of 0..3) {
        let t = a;
        a = b;
        if (k == 1) { break; }
        b = t;
    }
    if (a[0] != 1) { return 1; }
    return 0;
}
"#,
        "realias_swap_left_halfway_by_a_break",
        2,
        OptLevel::O0,
    );
}
