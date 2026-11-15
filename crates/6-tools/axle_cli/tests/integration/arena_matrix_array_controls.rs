//! The arena matrix, scalar-buffer controls: the buffers that must stay off the
//! arena, each for the one reason that makes a bump unsafe.
//!
//! A buffer bumped in the arena is reclaimed by its function's rewind and by
//! nothing else. So a buffer that outlives the frame (returned, parked in a
//! field, handed to a task), a buffer something else releases (an `own`
//! parameter), a buffer whose slots own storage and a buffer in an `async fn`
//! each keep the allocator, and each is held to as many releases as allocations.
//!
//! Every case reads the emitted module as well as the answer: a control that only
//! checked the answer would stay green on a compiler that bumped every buffer,
//! because a dangling pointer into recycled memory often still reads right.

use super::arena_matrix_support::{assert_balanced_run, assert_heap_array, assert_runs};

/// An array handed back to the caller outlives its frame. `xs[i] = i + 1`, so the
/// last slot of a buffer of `n` is `n`. The first result is read after the later
/// calls ran: a result that lived in the arena would hold another call's data.
const RETURNED: &str = r#"
@inline(never)
fn returned(n : i64) : i64[] {
    let mut xs : i64[] = new i64[n];
    let mut i : i64 = 0;
    while (i < n) {
        xs[i] = i + 1;
        i = i + 1;
    }
    return xs;
}

fn main() : i32 {
    let first : i64[] = returned(9);
    let mut s : i64 = 0;
    while (s < 50) {
        let n : i64 = 5 + s % 7;
        let xs : i64[] = returned(n);
        let len : i64 = xs.length;
        if (len != n) { return 1; }
        if (xs[n - 1] != n) { return 2; }
        s = s + 1;
    }
    if (first[8] != 9) { return 3; }
    return 0;
}
"#;

#[test]
fn test_arena_control_returned_array_stays_on_the_allocator() {
    assert_heap_array("am_returned_ir", RETURNED, "returned");
    assert_balanced_run("am_returned", RETURNED);
}

/// An array stored into a field belongs to the object, which may outlive the
/// function that built it. `h.xs[i] = i + 1`, so `total` is `n * (n + 1) / 2`.
const STORED_IN_FIELD: &str = r#"
class Holder {
    pub(file) xs : i64[];

    constructor(n : i64) {
        self.xs = new i64[n];
    }

    pub fn total(self) : i64 {
        let len : i64 = self.xs.length;
        let mut sum : i64 = 0;
        let mut i : i64 = 0;
        while (i < len) {
            sum = sum + self.xs[i];
            i = i + 1;
        }
        return sum;
    }
}

@inline(never)
fn attach(mut h : Holder, n : i64) : void {
    h.xs = new i64[n];
    let mut i : i64 = 0;
    while (i < n) {
        h.xs[i] = i + 1;
        i = i + 1;
    }
}

fn main() : i32 {
    let mut s : i64 = 0;
    while (s < 50) {
        let n : i64 = 4 + s % 6;
        let mut h : Holder = new Holder(3);
        attach(h, n);
        if (h.total() != n * (n + 1) / 2) { return 1; }
        s = s + 1;
    }
    return 0;
}
"#;

#[test]
fn test_arena_control_array_stored_in_a_field_stays_on_the_allocator() {
    assert_heap_array("am_field_ir", STORED_IN_FIELD, "attach");
    assert_balanced_run("am_field", STORED_IN_FIELD);
}

/// An `own` parameter takes the array and the callee releases it: a bumped block
/// handed to a callee that frees it would be a `free` of an address the allocator
/// never issued. `xs[i] = i`, so the sum is `n * (n - 1) / 2`.
const OWN_PARAMETER: &str = r#"
@inline(never)
fn consume(own xs : i64[]) : i64 {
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
fn give_away(n : i64) : i64 {
    let mut xs : i64[] = new i64[n];
    let mut i : i64 = 0;
    while (i < n) {
        xs[i] = i;
        i = i + 1;
    }
    return consume(xs);
}

fn main() : i32 {
    let mut s : i64 = 0;
    while (s < 50) {
        let n : i64 = 3 + s % 9;
        if (give_away(n) != n * (n - 1) / 2) { return 1; }
        s = s + 1;
    }
    return 0;
}
"#;

#[test]
fn test_arena_control_array_given_to_an_own_parameter_stays_on_the_allocator() {
    assert_heap_array("am_own_param_ir", OWN_PARAMETER, "give_away");
    assert_balanced_run("am_own_param", OWN_PARAMETER);
}

/// An array of objects owes a release per slot when it dies, and a rewind walks
/// no slot, so it stays on the allocator. `xs[i] = Item(3 * i)`: the sum is
/// `3 * (n * (n - 1) / 2)`.
const OBJECT_ELEMENTS: &str = r#"
class Item {
    pub(file) v : i64;

    constructor(v : i64) {
        self.v = v;
    }
}

@inline(never)
fn item_sum(n : i64) : i64 {
    let mut xs : Item[] = new Item[n];
    let mut i : i64 = 0;
    while (i < n) {
        xs[i] = new Item(i * 3);
        i = i + 1;
    }
    let mut sum : i64 = 0;
    i = 0;
    while (i < n) {
        sum = sum + xs[i].v;
        i = i + 1;
    }
    return sum;
}

fn main() : i32 {
    let mut s : i64 = 0;
    while (s < 50) {
        let n : i64 = 2 + s % 8;
        if (item_sum(n) != 3 * (n * (n - 1) / 2)) { return 1; }
        s = s + 1;
    }
    return 0;
}
"#;

#[test]
fn test_arena_control_array_of_objects_stays_on_the_allocator_and_balances() {
    assert_heap_array("am_object_elements_ir", OBJECT_ELEMENTS, "item_sum");
    assert_balanced_run("am_object_elements", OBJECT_ELEMENTS);
}

/// An array of strings owes a release per slot as well. Two slots take literals;
/// the length is the count asked for, `n`.
const STRING_ELEMENTS: &str = r#"
@inline(never)
fn name_count(n : i64) : i64 {
    let mut names : string[] = new string[n];
    names[0] = "alpha";
    names[1] = "beta";
    let len : i64 = names.length;
    return len;
}

fn main() : i32 {
    let mut s : i64 = 0;
    while (s < 30) {
        let n : i64 = 2 + s % 5;
        if (name_count(n) != n) { return 1; }
        s = s + 1;
    }
    return 0;
}
"#;

#[test]
fn test_arena_control_array_of_strings_stays_on_the_allocator_and_balances() {
    assert_heap_array("am_string_elements_ir", STRING_ELEMENTS, "name_count");
    assert_balanced_run("am_string_elements", STRING_ELEMENTS);
}

/// An array handed to a launched task is the task's: it runs after the launching
/// frame may have rewound. `a[i] = i + 1`, so the task sums `1 + ... + 10 = 55`.
const SPAWNED: &str = r#"
fn sum_task(a : i64[]) : i64 {
    let len : i64 = a.length;
    let mut t : i64 = 0;
    let mut i : i64 = 0;
    while (i < len) {
        t = t + a[i];
        i = i + 1;
    }
    return t;
}

@inline(never)
fn launch_sum(n : i64) : i64 {
    let mut a : i64[] = new i64[n];
    let mut i : i64 = 0;
    while (i < n) {
        a[i] = i + 1;
        i = i + 1;
    }
    let f : Future<i64> = spawn sum_task(a);
    let v : i64 = await f;
    return v;
}

fn main() : i32 {
    if (launch_sum(10) != 55) { return 1; }
    return 0;
}
"#;

#[test]
fn test_arena_control_array_handed_to_a_task_stays_on_the_allocator() {
    assert_heap_array("am_spawned_ir", SPAWNED, "launch_sum");
    assert_runs("am_spawned", SPAWNED);
}

/// A buffer in an `async fn` lives in a frame that outlives every suspension, so
/// no frame placement holds it: the sleep between the fill and the sum is a
/// suspension the buffer must survive. `0 + 1 + ... + 9 = 45`.
#[test]
fn test_arena_control_array_in_an_async_fn_computes_its_sum() {
    const SOURCE: &str = r#"
use std::concurrent::Async;

async fn async_total(n : i64) : i64 {
    let mut buf : i64[] = new i64[n];
    let mut i : i64 = 0;
    while (i < n) {
        buf[i] = i;
        i = i + 1;
    }
    await Async::sleep(1);
    let mut sum : i64 = 0;
    i = 0;
    while (i < n) {
        sum = sum + buf[i];
        i = i + 1;
    }
    return sum;
}

fn main() : i32 {
    let r : i64 = await async_total(10);
    if (r != 45) { return 1; }
    return 0;
}
"#;
    assert_runs("am_async_array", SOURCE);
}
