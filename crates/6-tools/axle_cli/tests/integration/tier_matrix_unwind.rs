//! Unwinding: what a frame owns when a `throw` leaves it is released on the
//! unwind edge, in every tier, exactly once.
//!
//! The normal exit of a function and its throwing exit are two paths to one
//! scope end, and a release planned for only one of them leaks or double-frees
//! on the other without changing the value the program computes. Each scenario
//! calls a function that holds storage of one tier and throws on some of its
//! calls, catches in the caller, and counts the destructors through the log or
//! holds the tally to balance, so the throwing calls are measured against the
//! returning ones.

use axle_common::abi::symbol;

use super::tier_matrix_support::{assert_balanced, assert_counted, counted_source, EmittedModule};

/// The exception every scenario throws.
const BOOM: &str = "exception Boom : RuntimeException { constructor(m : string) { super(m); } }
";

/// A stack object and a frame buffer, both live when `risky` throws, are
/// released on both its exits.
///
/// Five calls, k = 0..4, each builds one node: 5 drops whether the call returns
/// (k = 0, 1, 2) or throws (k = 3, 4). The returning calls add 0 + 1 + 2 = 3 to
/// the total and the throwing ones 100 each, so the total is 203 and the
/// witness stays quiet; a throw that skipped the frame buffer's slot changes
/// nothing observable, which is why the module is read for both slots.
#[test]
fn test_unwind_releases_a_stack_object_and_a_frame_buffer_on_both_exits() {
    const EXPECTED_DROPS: i32 = 5;
    const NO_FLOOR: u64 = 0;
    const SCENARIO: &str = r#"
@inline(never)
fn risky(log : Shared<Log>, k : i64) : i64 ! Boom {
    let a : Node = new Node(1, log);
    let mut buf = new i64[8];
    buf[0] = k;
    if (buf[0] > 2) { throw Boom("big"); }
    return buf[0];
}

fn scenario(log : Shared<Log>) : void {
    let mut total : i64 = 0;
    for (k of 0..5) {
        try { total = total + risky(log, k as i64); } catch e : Boom { total = total + 100; }
    }
    if (total != 203) { let extra : Node = new Node(0, log); }
}
"#;
    let scenario = [BOOM, SCENARIO].concat();
    let source = counted_source(EXPECTED_DROPS, &scenario);
    let module = EmittedModule::emit(&source, "unwind_stack");
    let risky = module.function("risky");
    risky.assert_object_slots(1, "the node is a frame slot the unwind edge must reach");
    risky.assert_array_slots(1, "the buffer is a frame slot, reclaimed by the frame pop");
    assert_counted("unwind_stack", EXPECTED_DROPS, &scenario, NO_FLOOR);
}

/// Two heap objects returned by a factory and alive in `risky` are dropped
/// whether it returns or throws.
///
/// Six calls, k = 0..5, build two nodes each: 12 drops. The odd k (1, 3, 5)
/// throw, so the witness expects three catches and stays quiet. The floor is
/// the twelve factory results, each a malloc.
#[test]
fn test_unwind_releases_heap_objects_on_both_exits() {
    const EXPECTED_DROPS: i32 = 12;
    const FACTORY_RESULTS: u64 = 12;
    const SCENARIO: &str = r#"
@inline(never)
fn make(v : i32, log : Shared<Log>) : Node {
    let n : Node = new Node(v, log);
    return n;
}

@inline(never)
fn risky(log : Shared<Log>, k : i32) : i32 ! Boom {
    let a : Node = make(k, log);
    let b : Node = make(k + 1, log);
    if (k % 2 == 1) { throw Boom("odd"); }
    return k;
}

fn scenario(log : Shared<Log>) : void {
    let mut seen : i32 = 0;
    for (k of 0..6) {
        try { let r = risky(log, k); } catch e : Boom { seen = seen + 1; }
    }
    if (seen != 3) { let extra : Node = new Node(0, log); }
}
"#;
    let scenario = [BOOM, SCENARIO].concat();
    assert_counted("unwind_heap", EXPECTED_DROPS, &scenario, FACTORY_RESULTS);
}

/// A huge mapping alive when its owner throws is unmapped on the unwind edge.
///
/// The mapping is handed to `consume`, which owns it: a buffer confined to the
/// throwing function would be an arena bump, so only an owned parameter puts a
/// mapping on the unwind edge.
///
/// Four calls, k = 0..3: k = 0 and 1 return 0 and 1, k = 2 and 3 throw and add
/// 10 each, so the total is 0 + 1 + 10 + 10 = 21. Four mappings are made, and
/// the balance requires four releases, throwing calls included.
#[test]
fn test_unwind_unmaps_a_huge_buffer_on_both_exits() {
    const EXPECTED_EXIT: i32 = 0;
    const MAPPINGS: u64 = 4;
    let source = [
        BOOM,
        r#"
@inline(never)
fn consume(own big : i64[], k : i64) : i64 ! Boom {
    if (k > 1) { throw Boom("x"); }
    return big[299999];
}

@inline(never)
fn risky(k : i64) : i64 ! Boom {
    let mut big : i64[] = new i64[300000];
    big[299999] = k;
    return consume(big, k);
}

fn main() : i32 {
    let mut total : i64 = 0;
    for (k of 0..4) {
        try { total = total + risky(k as i64); } catch e : Boom { total = total + 10; }
    }
    if (total != 21) { return 1; }
    return 0;
}
"#,
    ]
    .concat();
    let module = EmittedModule::emit(&source, "unwind_huge");
    let risky = module.function("risky");
    risky.assert_allocates_from_huge_tier("the buffer is past the huge threshold");
    risky.assert_never_calls(symbol::HUGE_FREE, "`consume` owns the mapping");
    let consume = module.function("consume");
    consume.assert_calls(
        symbol::HUGE_FREE,
        "the mapping is released by the dispatcher on its exits",
    );
    consume.assert_never_calls(symbol::FREE, "a mapping must not reach libc `free`");
    assert_balanced("unwind_huge", &source, EXPECTED_EXIT, MAPPINGS);
}

/// A shared handle copied inside a throwing callee is released once on the
/// unwind edge, so the object survives to its own scope end.
///
/// `risky` copies the handle and throws; the caller catches and checks that
/// nothing was destroyed (log 0). A double release on the unwind edge destroys
/// tag 4 early and the witness builds tag 9; a missing release leaves the
/// object alive past the end. Both change the log from 4.
#[test]
fn test_unwind_releases_a_copied_shared_handle_once() {
    const EXPECTED_LOG: i32 = 4;
    const NO_FLOOR: u64 = 0;
    const SCENARIO: &str = r#"
@inline(never)
fn risky(s : Shared<Tag>, k : i32) : i32 ! Boom {
    let t = s;
    if (k > 0) { throw Boom("x"); }
    return t.v;
}

fn scenario(log : Shared<Log>) : void {
    let a : Shared<Tag> = share new Tag(4, log);
    try { let r = risky(a, 1); } catch e : Boom { }
    if (log.n != 0) { let early : Tag = new Tag(9, log); }
}
"#;
    let scenario = [BOOM, SCENARIO].concat();
    assert_counted("unwind_shared", EXPECTED_LOG, &scenario, NO_FLOOR);
}

/// An object array filled up to the throw drops exactly the slots it filled.
///
/// `fill` stores a node per iteration and throws after storing slot 3, so
/// slots 0..3 hold nodes (four) and slots 4 and 5 are null. The unwind walks
/// the array: 4 drops.
#[test]
fn test_unwind_walks_only_the_filled_slots_of_an_object_array() {
    const EXPECTED_DROPS: i32 = 4;
    const NO_FLOOR: u64 = 0;
    const SCENARIO: &str = r#"
@inline(never)
fn fill(log : Shared<Log>, stop : i32) : void ! Boom {
    let mut xs : Node[] = new Node[6];
    for (i of 0..6) {
        xs[i as i64] = new Node(i, log);
        if (i == stop) { throw Boom("x"); }
    }
}

fn scenario(log : Shared<Log>) : void {
    try { fill(log, 3); } catch e : Boom { }
}
"#;
    let scenario = [BOOM, SCENARIO].concat();
    assert_counted("unwind_array", EXPECTED_DROPS, &scenario, NO_FLOOR);
}

/// Every frame of a throwing recursion releases its own heap object.
///
/// `deep(4)` descends through depths 4, 3, 2, 1, 0, building a node in each
/// frame, and throws at depth 0: five nodes, five drops, one per frame.
#[test]
fn test_unwind_through_recursive_frames_drops_each_frames_object_once() {
    const EXPECTED_DROPS: i32 = 5;
    const FRAME_OBJECTS: u64 = 5;
    const SCENARIO: &str = r#"
@inline(never)
fn make(v : i32, log : Shared<Log>) : Node {
    let n : Node = new Node(v, log);
    return n;
}

@inline(never)
fn deep(depth : i32, log : Shared<Log>) : i32 ! Boom {
    let n : Node = make(depth, log);
    if (depth == 0) { throw Boom("bottom"); }
    return deep(depth - 1, log) + 1;
}

fn scenario(log : Shared<Log>) : void {
    try { let r = deep(4, log); } catch e : Boom { }
}
"#;
    let scenario = [BOOM, SCENARIO].concat();
    assert_counted("unwind_recursion", EXPECTED_DROPS, &scenario, FRAME_OBJECTS);
}

/// The callee's locals drop before the handler runs, and `finally` runs after
/// the handler.
///
/// `risky` builds tag 1 and throws: the unwind drops it (log 1). The handler
/// builds and drops tag 3 (log 13) and `finally` builds and drops tag 4
/// (log 134). A handler that ran before the callee's cleanup reads 31 then 314.
#[test]
fn test_unwind_orders_callee_cleanup_handler_and_finally() {
    const EXPECTED_LOG: i32 = 134;
    const NO_FLOOR: u64 = 0;
    const SCENARIO: &str = r#"
@inline(never)
fn risky(log : Shared<Log>) : void ! Boom {
    let a : Tag = new Tag(1, log);
    throw Boom("x");
}

fn scenario(log : Shared<Log>) : void {
    try {
        risky(log);
    } catch e : Boom {
        let c : Tag = new Tag(3, log);
    } finally {
        let d : Tag = new Tag(4, log);
    }
}
"#;
    let scenario = [BOOM, SCENARIO].concat();
    assert_counted("unwind_finally", EXPECTED_LOG, &scenario, NO_FLOOR);
}
