//! Heap tier: an object that outlives its frame is one `malloc`, owned by one
//! name at a time, and released exactly once by whoever holds it last.
//!
//! The transfers covered are the ones an allocation can take: returned to the
//! caller, returned through several frames, stored in a field of a returned
//! owner, handed down a chain of `own` parameters, reassigned in a loop, and
//! set and cleared through a nullable field. Each program counts its
//! destructors through a shared log and is held to as many releases as
//! allocations, with a floor on the allocations so a deleted allocation cannot
//! make the balance trivial.
//!
//! Objects here are always reached through a returned or `own`-passed
//! position, so none of them is a candidate for the frame or for the arena.

use axle_common::abi::symbol;

use super::tier_matrix_support::{assert_balanced, assert_counted, counted_source, EmittedModule};

/// A returned object is allocated by the factory and released by the caller.
///
/// The loop binds six factory results, one per iteration, and each is dropped
/// at its iteration's end: the log reads 6. The factory must hold the `malloc`
/// and no `free`; the caller must hold the `free` and no `malloc`, because
/// neither frame may release or allocate what the other owns.
#[test]
fn test_heap_returned_object_is_allocated_by_the_factory_and_freed_by_the_caller() {
    const EXPECTED_DROPS: i32 = 6;
    const ALLOCATION_FLOOR: u64 = 6;
    const SCENARIO: &str = r#"
@inline(never)
fn make(v : i32, log : Shared<Log>) : Node {
    let n : Node = new Node(v, log);
    return n;
}

@inline(never)
fn scenario(log : Shared<Log>) : void {
    for (i of 0..6) { let a : Node = make(i, log); }
}
"#;
    let module = EmittedModule::emit(&counted_source(EXPECTED_DROPS, SCENARIO), "heap_factory");
    let make = module.function("make");
    make.assert_calls(
        symbol::MALLOC,
        "an object that leaves its frame is a heap block",
    );
    make.assert_never_calls(symbol::FREE, "the caller owns the returned block");
    let scenario = module.function("scenario");
    scenario.assert_calls(symbol::FREE, "the holder of the result releases it");
    scenario.assert_never_calls(
        symbol::MALLOC,
        "the caller allocates nothing of its own here",
    );
    assert_counted("heap_factory", EXPECTED_DROPS, SCENARIO, ALLOCATION_FLOOR);
}

/// An object stored in a field of a returned owner is freed by the owner's
/// teardown, once per owner.
///
/// `build` is called twice and each owner holds one node, so the log reads 2.
/// A teardown that skipped the field leaves it at 0; one that released the
/// node both at the constructor's return and at the owner's end reads 4.
#[test]
fn test_heap_object_stored_in_a_field_is_freed_by_the_owners_teardown() {
    const EXPECTED_DROPS: i32 = 2;
    const ALLOCATION_FLOOR: u64 = 2;
    const SCENARIO: &str = r#"
class Hold {
    inner : Node;
    constructor(own n : Node) { self.inner = n; }
}

@inline(never)
fn build(log : Shared<Log>) : Hold {
    let n : Node = new Node(1, log);
    return new Hold(own n);
}

fn scenario(log : Shared<Log>) : void {
    let h : Hold = build(log);
    let h2 : Hold = build(log);
}
"#;
    let module = EmittedModule::emit(&counted_source(EXPECTED_DROPS, SCENARIO), "heap_field");
    let build = module.function("build");
    build.assert_calls(symbol::MALLOC, "the owner it returns is a heap block");
    build.assert_never_calls(
        symbol::FREE,
        "the owner hands the node on, it does not drop it",
    );
    assert_counted("heap_field", EXPECTED_DROPS, SCENARIO, ALLOCATION_FLOOR);
}

/// A named file-scope constant drives the allocation count of a heap loop.
///
/// `ROUNDS` is 5, so five factory results are bound and dropped and the log
/// reads 5. The constant is read at the loop bound, so a constant that failed
/// to fold would change the count rather than the type.
#[test]
fn test_heap_loop_bounded_by_a_global_constant_releases_every_object() {
    const EXPECTED_DROPS: i32 = 5;
    const ALLOCATION_FLOOR: u64 = 5;
    const SCENARIO: &str = r#"
const ROUNDS : i32 = 5;

@inline(never)
fn make(v : i32, log : Shared<Log>) : Node {
    let n : Node = new Node(v, log);
    return n;
}

fn scenario(log : Shared<Log>) : void {
    for (i of 0..ROUNDS) { let a : Node = make(i, log); }
}
"#;
    assert_counted(
        "heap_global_bound",
        EXPECTED_DROPS,
        SCENARIO,
        ALLOCATION_FLOOR,
    );
}

/// A chain of `own` parameters moves one block down three frames and releases
/// it once, in the last callee.
///
/// The node holds 5; each stage adds 1 on the way back, so `stage1` returns
/// 5 + 1 + 1 = 7. The witness builds an extra node when the value is wrong,
/// which moves the log off 1. Two releases (a stage that also freed what it
/// forwarded) would read 2.
#[test]
fn test_heap_own_chain_releases_the_block_once_in_the_last_callee() {
    const EXPECTED_DROPS: i32 = 1;
    const ALLOCATION_FLOOR: u64 = 1;
    const SCENARIO: &str = r#"
@inline(never)
fn stage3(own n : Node) : i32 { return n.v; }

@inline(never)
fn stage2(own n : Node) : i32 { return stage3(own n) + 1; }

@inline(never)
fn stage1(own n : Node) : i32 { return stage2(own n) + 1; }

fn scenario(log : Shared<Log>) : void {
    let k : i32 = stage1(new Node(5, log));
    if (k != 7) { let extra : Node = new Node(0, log); }
}
"#;
    let module = EmittedModule::emit(&counted_source(EXPECTED_DROPS, SCENARIO), "heap_own_chain");
    module
        .function("stage3")
        .assert_calls(symbol::FREE, "the last owner releases the block");
    module
        .function("stage2")
        .assert_never_calls(symbol::FREE, "a forwarding stage owes nothing");
    module
        .function("stage1")
        .assert_never_calls(symbol::FREE, "a forwarding stage owes nothing");
    assert_counted("heap_own_chain", EXPECTED_DROPS, SCENARIO, ALLOCATION_FLOOR);
}

/// An object returned through three frames is allocated once, forwarded twice
/// without a release, and dropped once by the outermost caller.
///
/// The node holds 7 and the witness reads it back, so the log is 1 when the
/// value arrives intact.
#[test]
fn test_heap_object_returned_through_three_frames_is_released_once() {
    const EXPECTED_DROPS: i32 = 1;
    const ALLOCATION_FLOOR: u64 = 1;
    const SCENARIO: &str = r#"
@inline(never)
fn l3(v : i32, log : Shared<Log>) : Node {
    let n : Node = new Node(v, log);
    return n;
}

@inline(never)
fn l2(v : i32, log : Shared<Log>) : Node {
    let n : Node = l3(v, log);
    return n;
}

@inline(never)
fn l1(v : i32, log : Shared<Log>) : Node {
    let n : Node = l2(v, log);
    return n;
}

fn scenario(log : Shared<Log>) : void {
    let a : Node = l1(7, log);
    if (a.v != 7) { let extra : Node = new Node(0, log); }
}
"#;
    let module = EmittedModule::emit(&counted_source(EXPECTED_DROPS, SCENARIO), "heap_frames");
    module
        .function("l3")
        .assert_calls(symbol::MALLOC, "the innermost frame allocates");
    for forwarder in ["l2", "l1"] {
        let frame = module.function(forwarder);
        frame.assert_never_calls(symbol::MALLOC, "a forwarding frame allocates nothing");
        frame.assert_never_calls(symbol::FREE, "a forwarding frame releases nothing");
    }
    assert_counted("heap_frames", EXPECTED_DROPS, SCENARIO, ALLOCATION_FLOOR);
}

/// Reassigning an owned local releases the displaced object each time.
///
/// Tags 0, 1, 2, 3 are built in turn into one name. Each store releases the
/// previous one, so the log reads 0 (tag 0), 1, 12, and tag 3 at scope exit
/// makes 123. A displaced object that was abandoned leaves the digit out.
#[test]
fn test_heap_reassigned_local_releases_each_displaced_object_in_order() {
    const EXPECTED_LOG: i32 = 123;
    const ALLOCATION_FLOOR: u64 = 4;
    const SCENARIO: &str = r#"
@inline(never)
fn make(v : i32, log : Shared<Log>) : Tag {
    let t : Tag = new Tag(v, log);
    return t;
}

fn scenario(log : Shared<Log>) : void {
    var a : Tag = make(0, log);
    for (i of 1..4) { a = make(i, log); }
}
"#;
    assert_counted("heap_reassign", EXPECTED_LOG, SCENARIO, ALLOCATION_FLOOR);
}

/// A nullable owner field is set, replaced, cleared and set again, each value
/// released exactly when it is displaced, and the last with the holder.
///
/// Tag 1 is stored (nothing displaced), tag 2 replaces it (log 1), `null`
/// clears tag 2 (log 12), tag 3 is stored over `null` (nothing), and the
/// holder's end releases tag 3: 123.
#[test]
fn test_heap_nullable_owner_field_releases_on_replace_clear_and_teardown() {
    const EXPECTED_LOG: i32 = 123;
    const ALLOCATION_FLOOR: u64 = 3;
    const SCENARIO: &str = r#"
class Maybe {
    pub cur : Tag | null = null;
    constructor() {}
}

@inline(never)
fn make(v : i32, log : Shared<Log>) : Tag {
    let t : Tag = new Tag(v, log);
    return t;
}

fn scenario(log : Shared<Log>) : void {
    var m : Maybe = new Maybe();
    m.cur = make(1, log);
    m.cur = make(2, log);
    m.cur = null;
    m.cur = make(3, log);
}
"#;
    assert_counted("heap_nullable", EXPECTED_LOG, SCENARIO, ALLOCATION_FLOOR);
}

/// A returned owner holding a dynamic buffer frees the buffer with the owner.
///
/// `build(16)` allocates the table and a 16-slot buffer, stores 4 at slot 0
/// and 9 at slot 15, and `main` reads slots 0, 15 and 7: 4 + 9 + 0 = 13. The
/// floor of two is the table and its buffer.
#[test]
fn test_heap_owner_with_a_dynamic_buffer_frees_both_blocks() {
    const EXPECTED_EXIT: i32 = 13;
    const ALLOCATION_FLOOR: u64 = 2;
    let source = r#"
class Table {
    data : i64[];
    constructor(n : i64) { self.data = new i64[n]; }
    pub fn put(mut self, i : i64, v : i64) : void { self.data[i] = v; }
    pub fn at(self, i : i64) : i64 { return self.data[i]; }
}

@inline(never)
fn build(n : i64) : Table {
    let t : Table = new Table(n);
    t.put(0, 4);
    t.put(n - 1, 9);
    return t;
}

fn main() : i32 {
    let t : Table = build(16);
    return (t.at(0) + t.at(15) + t.at(7)) as i32;
}
"#;
    assert_balanced("heap_table", source, EXPECTED_EXIT, ALLOCATION_FLOOR);
}

/// An `own` parameter forces the heap, and the callee releases the block.
///
/// `hand_over(40)` builds a cell holding 40, `bump` makes it 41, `take` returns
/// 41, and adding 1 gives 42. The same cell lent to a borrowing callee is a
/// frame slot in the stack matrix, so this is the twin that keeps that guard
/// from passing on a compiler that never uses the heap.
#[test]
fn test_heap_object_handed_to_an_own_parameter_is_allocated_and_freed_by_the_callee() {
    const EXPECTED_EXIT: i32 = 42;
    const ALLOCATION_FLOOR: u64 = 1;
    const SOURCE: &str = r#"
class Cell {
    pub v : i64;
    constructor(v : i64) { self.v = v; }
    pub fn bump(mut self) : void { self.v = self.v + 1; }
}

@inline(never)
fn take(own c : Cell) : i64 { return c.v; }

@inline(never)
fn hand_over(k : i64) : i64 {
    let c : Cell = new Cell(k);
    c.bump();
    return take(own c) + 1;
}

fn main() : i32 {
    return hand_over(40) as i32;
}
"#;
    let module = EmittedModule::emit(SOURCE, "heap_own_twin");
    let hand_over = module.function("hand_over");
    hand_over.assert_calls(
        symbol::MALLOC,
        "an `own` argument is retained, so it is a heap block",
    );
    hand_over.assert_never_calls(symbol::FREE, "the callee took the release with the block");
    hand_over.assert_object_slots(0, "a retained object is never a frame slot");
    module
        .function("take")
        .assert_calls(symbol::FREE, "the callee owns the block it was handed");
    assert_balanced("heap_own_twin", SOURCE, EXPECTED_EXIT, ALLOCATION_FLOOR);
}
