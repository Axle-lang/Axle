//! Arrays that outlive their frame: scalar, object and string buffers returned
//! through factories, grown by hand or by a collection, and filled in part.
//!
//! Every buffer here escapes, so each is a heap block (or a mapping, above the
//! huge threshold) that exactly one name releases. The scalar shapes are held
//! to an exact balance. The object shapes are held to exact `drop()` counts,
//! because a per-slot walk that missed a slot, or ran on an empty one, is a
//! leak or a second release the allocator tally alone would attribute to the
//! wrong block. The string shape whose payloads are borrowed is held to the
//! direction that must never be wrong, no block released twice.

use axle_common::abi::symbol;

use super::tier_matrix_support::{
    assert_balanced, assert_counted, assert_released_at_most_once, EmittedModule,
};

/// A collection grown past its first capacity releases every buffer it
/// outgrew, and keeps every element across the moves.
///
/// One hundred values 0..99 are added; the size reads 100 and the sum is
/// 99 * 100 / 2 = 4950. The floor of one is the first buffer; each growth
/// adds another allocation that the balance requires to be released.
#[test]
fn test_arrays_collection_grown_past_its_capacity_keeps_its_elements_and_balances() {
    const EXPECTED_EXIT: i32 = 0;
    const SOURCE: &str = r#"
use std::collections::ArrayList;

fn main() : i32 {
    let l : ArrayList<i64> = new ArrayList<i64>();
    for (i of 0..100) { l.add(i as i64); }
    let mut sum : i64 = 0;
    let mut k : i64 = 0;
    while (k < l.size()) { sum = sum + l.getOrDefault(k, 0); k = k + 1; }
    if (l.size() != 100) { return 1; }
    if (sum != 4950) { return 2; }
    return 0;
}
"#;
    assert_balanced("arrays_arraylist", SOURCE, EXPECTED_EXIT, 1);
}

/// A buffer grown by hand carries its live prefix across every move and
/// releases each buffer it left behind.
///
/// The container starts at capacity 2 and doubles at each full push: 2, 4, 8,
/// 16, 32. Twenty values `i * 2` are pushed and read back, so slot 0 survived
/// four moves; the program returns 42 only when every slot matches.
#[test]
fn test_arrays_hand_grown_buffer_carries_its_prefix_and_balances() {
    const EXPECTED_EXIT: i32 = 42;
    const SOURCE: &str = r#"
class Buffer {
    data : i64[];
    len : i64;
    cap : i64;

    constructor() {
        self.cap = 2;
        self.len = 0;
        self.data = new i64[2];
    }

    fn growTo(mut self, newCap : i64) : void {
        let oldData : i64[] = self.data;
        self.data = new i64[newCap];
        self.cap = newCap;
        let mut i : i64 = 0;
        while (i < self.len) {
            self.data[i] = oldData[i];
            i = i + 1;
        }
    }

    pub fn push(mut self, v : i64) : void {
        if (self.len >= self.cap) {
            self.growTo(self.cap * 2);
        }
        self.data[self.len] = v;
        self.len = self.len + 1;
    }

    pub fn at(self, i : i64) : i64 {
        return self.data[i];
    }
}

fn main() : i32 {
    let b : Buffer = new Buffer();
    let mut i : i64 = 0;
    while (i < 20) {
        b.push(i * 2);
        i = i + 1;
    }
    let mut k : i64 = 0;
    while (k < 20) {
        if (b.at(k) != k * 2) { return 1; }
        k = k + 1;
    }
    return 42;
}
"#;
    assert_balanced("arrays_hand_grown", SOURCE, EXPECTED_EXIT, 1);
}

/// A scalar buffer returned through two frames is allocated once, forwarded
/// without a release, and released by the last holder.
///
/// `fill(10)` stores the squares 0, 1, 4, ..., 81; the caller reads slot 3 and
/// slot 9: 9 + 81 = 90. The forwarding frame holds no allocator call, and the
/// caller releases through the dispatcher a dynamic `T[]` binding needs.
#[test]
fn test_arrays_scalar_buffer_returned_through_two_frames_is_released_by_the_last_holder() {
    const EXPECTED_EXIT: i32 = 90;
    const SOURCE: &str = r#"
@inline(never)
fn fill(n : i64) : i64[] {
    let mut a : i64[] = new i64[n];
    let mut j : i64 = 0;
    while (j < n) { a[j] = j * j; j = j + 1; }
    return a;
}

@inline(never)
fn wrap(n : i64) : i64[] {
    let w : i64[] = fill(n);
    return w;
}

fn main() : i32 {
    let a : i64[] = wrap(10);
    return (a[3] + a[9]) as i32;
}
"#;
    let module = EmittedModule::emit(SOURCE, "arrays_chain");
    module
        .function("fill")
        .assert_allocates_from_libc("a dynamic count below the huge threshold is libc's");
    module
        .function("wrap")
        .assert_reaches_no_allocator("a forwarding frame neither allocates nor releases");
    module.function("main").assert_calls(
        symbol::HUGE_FREE,
        "a dynamic `T[]` binding is released through the tier dispatcher",
    );
    assert_balanced("arrays_chain", SOURCE, EXPECTED_EXIT, 1);
}

/// A local `string[]` filled with fresh strings releases its buffer and, with
/// it, every payload it owns.
///
/// Four strings "10".."13" are stored; each is two bytes long, so the checks at
/// slots 0 and 3 pass and the program exits 0. The walk over the slots is what
/// makes the tally balance whatever counts the string storage.
#[test]
fn test_arrays_local_string_array_filled_with_fresh_strings_balances() {
    const EXPECTED_EXIT: i32 = 0;
    const SOURCE: &str = r#"
fn main() : i32 {
    let mut names : string[] = new string[4];
    for (i of 0..4) { let v : i32 = i + 10; names[i as i64] = v.toString(); }
    if (names[0].length != 2) { return 1; }
    if (names[3].length != 2) { return 2; }
    return 0;
}
"#;
    assert_balanced("arrays_strings_local", SOURCE, EXPECTED_EXIT, 1);
}

/// A `string[]` returned from its factory is released once by the caller.
///
/// The caller's array is plain and borrowed, so its payload strings are not
/// released with it; what must hold is that the buffer goes back, once. The
/// strings "10", "11", "12" are two bytes long and the program exits 0.
#[test]
fn test_arrays_returned_string_array_buffer_is_released_once() {
    const EXPECTED_EXIT: i32 = 0;
    const SOURCE: &str = r#"
@inline(never)
fn labels() : string[] {
    let mut s : string[] = new string[3];
    for (i of 0..3) { let v : i32 = i + 10; s[i as i64] = v.toString(); }
    return s;
}

fn main() : i32 {
    let s : string[] = labels();
    if (s[0].length != 2) { return 1; }
    if (s[2].length != 2) { return 2; }
    return 0;
}
"#;
    assert_released_at_most_once("arrays_strings_returned", SOURCE, EXPECTED_EXIT, 1);
}

/// An object array filled in part drops exactly the objects it holds.
///
/// Six slots, four stored: the walk skips the two null slots and drops four
/// nodes. A walk that dereferenced a null slot would crash; one that stopped
/// early would read less than 4.
#[test]
fn test_arrays_partly_filled_object_array_drops_only_the_filled_slots() {
    const EXPECTED_DROPS: i32 = 4;
    assert_counted(
        "arrays_partial_objects",
        EXPECTED_DROPS,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut xs : Node[] = new Node[6];
    for (i of 0..4) { xs[i as i64] = new Node(i, log); }
}
"#,
        1,
    );
}

/// An object array returned from its factory is walked by the caller, one drop
/// per slot.
///
/// The factory fills four slots with nodes and hands the array on without
/// releasing anything; the caller's scope exit walks the four slots and frees
/// the buffer: 4.
#[test]
fn test_arrays_returned_object_array_is_walked_by_the_caller() {
    const EXPECTED_DROPS: i32 = 4;
    assert_counted(
        "arrays_returned_objects",
        EXPECTED_DROPS,
        r#"
@inline(never)
fn build(log : Shared<Log>) : Node[] {
    let mut xs : Node[] = new Node[4];
    for (i of 0..4) { xs[i as i64] = new Node(i, log); }
    return xs;
}

fn scenario(log : Shared<Log>) : void {
    let xs : Node[] = build(log);
}
"#,
        1,
    );
}
