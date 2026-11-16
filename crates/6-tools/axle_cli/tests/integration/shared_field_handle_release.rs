//! An object whose `Shared<T>` field is read and kept elsewhere is still
//! released at its own scope exit.
//!
//! The handle that leaves takes a count of its own wherever it lands — a
//! constructor's store, a `return`, a coroutine frame — so the object it was
//! read out of owes nothing to it. When the escape or the exit read the handle
//! as a pointer into the object instead, the object was kept alive with
//! everything it owns, and the leak showed only on the counter.
//!
//! Counted at `O0`: the optimiser drops an allocation nothing reads, and at
//! `O2` the leaked object disappears from the tally along with its release.

use axle_codegen::OptLevel;

use super::alloc_stats::tally_at;

/// How many times each program builds an owner and lets its handle go.
const ROUNDS: u32 = 50;

/// The classes every program below shares: an owner holding a handle and a
/// buffer of its own, and a keeper whose constructor stores the handle.
const CLASSES: &str = "class Table { pub n : i32 = 1; }

class Owner {
    pub table : Shared<Table>;
    pub data : i64[];
    constructor(t : Shared<Table>) { self.table = t; self.data = new i64[8]; }
}

class Keeper {
    pub table : Shared<Table>;
    constructor(t : Shared<Table>) { self.table = t; }
}
";

/// A program calling `step` (a function `step(t) : i32` answering `1`) every
/// round, exiting `0` when every round answered.
fn program(step: &str) -> String {
    format!(
        "{CLASSES}
{step}

fn main() : i32 {{
    let t : Shared<Table> = share new Table();
    let mut seen : i32 = 0;
    let mut i : i32 = 0;
    while (i < {ROUNDS}) {{
        seen = seen + step(t);
        i = i + 1;
    }}
    return seen - {ROUNDS};
}}
"
    )
}

fn assert_balanced(tag: &str, step: &str) {
    let (allocs, frees) = tally_at(&program(step), tag, OptLevel::O0);
    assert!(
        allocs > 0,
        "{tag}: the program allocates nothing to release"
    );
    assert_eq!(
        allocs, frees,
        "{tag}: {allocs} allocations, {frees} releases — the owner was kept alive \
         by the handle it lent"
    );
}

#[test]
fn test_owner_whose_handle_a_constructor_keeps_is_released() {
    assert_balanced(
        "kept_by_a_constructor",
        "fn step(t : Shared<Table>) : i32 {
    let o : Owner = new Owner(t);
    let k : Keeper = new Keeper(o.table);
    return k.table.n;
}",
    );
}

#[test]
fn test_owner_whose_handle_is_returned_is_released() {
    assert_balanced(
        "returned",
        "fn handle(t : Shared<Table>) : Shared<Table> {
    let o : Owner = new Owner(t);
    return o.table;
}

fn step(t : Shared<Table>) : i32 {
    let h = handle(t);
    return h.n;
}",
    );
}

#[test]
fn test_owner_whose_handle_a_returned_object_keeps_is_released() {
    assert_balanced(
        "kept_by_a_returned_object",
        "fn make(t : Shared<Table>) : Keeper {
    let o : Owner = new Owner(t);
    return new Keeper(o.table);
}

fn step(t : Shared<Table>) : i32 {
    let k = make(t);
    return k.table.n;
}",
    );
}

#[test]
fn test_owner_whose_handle_a_coroutine_takes_is_released() {
    assert_balanced(
        "taken_by_a_coroutine",
        "async fn readIt(t : Shared<Table>) : i32 {
    await Async::sleep(0);
    return t.n;
}

fn step(t : Shared<Table>) : i32 {
    let o : Owner = new Owner(t);
    let f = readIt(o.table);
    return await f;
}",
    );
}
