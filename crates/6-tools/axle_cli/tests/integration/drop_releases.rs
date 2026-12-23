//! Where an object's single release lands: scope exits, reassignments, explicit
//! `drop`, ownership transfers, shared and weak handles, collections, traits,
//! exceptions and launches.
//!
//! Each program counts its `drop()` calls through a shared log and exits with
//! the difference from the count it expects, and is held to as many releases
//! as allocations.

use axle_codegen::OptLevel;

use super::alloc_stats::{build_source_and_run_at, AllocCounter};
use super::drop_support::assert_drop_count;

#[test]
fn test_local_at_scope_exit() {
    assert_drop_count(
        "local_at_scope_exit",
        1,
        r#"
fn scenario(log : Shared<Log>) : void { let a : Node = new Node(1, log); }
"#,
    );
}

#[test]
fn test_loop_of_locals() {
    assert_drop_count(
        "loop_of_locals",
        10,
        r#"
fn scenario(log : Shared<Log>) : void {
    for (i of 0..10) { let a : Node = new Node(i, log); }
}
"#,
    );
}

#[test]
fn test_nested_blocks() {
    assert_drop_count(
        "nested_blocks",
        3,
        r#"
fn scenario(log : Shared<Log>) : void {
    let a : Node = new Node(1, log);
    { let b : Node = new Node(2, log); { let c : Node = new Node(3, log); } }
}
"#,
    );
}

#[test]
fn test_reassignment_releases_the_displaced_object() {
    assert_drop_count(
        "reassignment_releases_the_displaced_object",
        3,
        r#"
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    a = new Node(2, log);
    a = new Node(3, log);
}
"#,
    );
}

#[test]
fn test_reassignment_in_a_loop() {
    assert_drop_count(
        "reassignment_in_a_loop",
        6,
        r#"
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(0, log);
    for (i of 0..5) { a = new Node(i, log); }
}
"#,
    );
}

#[test]
fn test_explicit_drop_without_rebind_drops_once() {
    assert_drop_count(
        "explicit_drop_without_rebind_drops_once",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    drop a;
}
"#,
    );
}

#[test]
fn test_explicit_drop_then_rebind() {
    assert_drop_count(
        "explicit_drop_then_rebind",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    drop a;
    a = new Node(2, log);
}
"#,
    );
}

#[test]
fn test_explicit_drop_then_rebind_twice() {
    assert_drop_count(
        "explicit_drop_then_rebind_twice",
        3,
        r#"
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    drop a;
    a = new Node(2, log);
    drop a;
    a = new Node(3, log);
}
"#,
    );
}

#[test]
fn test_explicit_drop_then_rebind_in_a_loop() {
    assert_drop_count(
        "explicit_drop_then_rebind_in_a_loop",
        4,
        r#"
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(9, log);
    for (i of 0..3) { drop a; a = new Node(i, log); }
}
"#,
    );
}

#[test]
fn test_explicit_drop_then_rebind_in_a_taken_branch() {
    assert_drop_count(
        "explicit_drop_then_rebind_in_a_taken_branch",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    if (log.n == 0) { drop a; a = new Node(2, log); }
}
"#,
    );
}

#[test]
fn test_explicit_drop_then_rebind_in_a_skipped_branch() {
    assert_drop_count(
        "explicit_drop_then_rebind_in_a_skipped_branch",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    if (log.n == 7) { drop a; a = new Node(2, log); }
}
"#,
    );
}

#[test]
fn test_explicit_drop_in_a_branch_then_rebind_after_the_join() {
    assert_drop_count(
        "explicit_drop_in_a_branch_then_rebind_after_the_join",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    if (log.n == 0) { drop a; }
    a = new Node(2, log);
}
"#,
    );
}

#[test]
fn test_own_move_then_rebind() {
    assert_drop_count(
        "own_move_then_rebind",
        2,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    eat(own a);
    a = new Node(2, log);
}
"#,
    );
}

#[test]
fn test_own_move_then_rebind_in_a_loop() {
    assert_drop_count(
        "own_move_then_rebind_in_a_loop",
        4,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(9, log);
    for (i of 0..3) { eat(own a); a = new Node(i, log); }
}
"#,
    );
}

#[test]
fn test_own_move_then_rebind_to_a_factory_result() {
    assert_drop_count(
        "own_move_then_rebind_to_a_factory_result",
        2,
        r#"
fn eat(own n : Node) : void {}
fn remake(log : Shared<Log>) : Node { return new Node(7, log); }
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    eat(own a);
    a = remake(log);
}
"#,
    );
}

#[test]
fn test_own_move_then_rebind_then_move_again() {
    assert_drop_count(
        "own_move_then_rebind_then_move_again",
        2,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    eat(own a);
    a = new Node(2, log);
    eat(own a);
}
"#,
    );
}

#[test]
fn test_own_move_then_rebind_in_a_taken_branch() {
    assert_drop_count(
        "own_move_then_rebind_in_a_taken_branch",
        2,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    if (log.n == 0) { eat(own a); a = new Node(2, log); }
}
"#,
    );
}

#[test]
fn test_own_move_then_rebind_in_a_skipped_branch() {
    assert_drop_count(
        "own_move_then_rebind_in_a_skipped_branch",
        1,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    if (log.n == 7) { eat(own a); a = new Node(2, log); }
}
"#,
    );
}

#[test]
fn test_own_move_in_a_taken_branch_then_rebind_after_the_join() {
    assert_drop_count(
        "own_move_in_a_taken_branch_then_rebind_after_the_join",
        2,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    if (log.n == 0) { eat(own a); }
    a = new Node(2, log);
}
"#,
    );
}

#[test]
fn test_own_move_in_a_skipped_branch_then_rebind_after_the_join() {
    assert_drop_count(
        "own_move_in_a_skipped_branch_then_rebind_after_the_join",
        2,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    if (log.n == 7) { eat(own a); }
    a = new Node(2, log);
}
"#,
    );
}

#[test]
fn test_own_move_in_a_taken_branch_without_rebind() {
    assert_drop_count(
        "own_move_in_a_taken_branch_without_rebind",
        1,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    let a : Node = new Node(1, log);
    if (log.n == 0) { eat(own a); }
}
"#,
    );
}

#[test]
fn test_own_move_in_a_skipped_branch_without_rebind() {
    assert_drop_count(
        "own_move_in_a_skipped_branch_without_rebind",
        1,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    let a : Node = new Node(1, log);
    if (log.n == 7) { eat(own a); }
}
"#,
    );
}

#[test]
fn test_own_move_of_a_call_result_in_a_taken_branch() {
    assert_drop_count(
        "own_move_of_a_call_result_in_a_taken_branch",
        1,
        r#"
fn eat(own n : Node) : void {}
fn make(log : Shared<Log>) : Node { return new Node(1, log); }
fn scenario(log : Shared<Log>) : void {
    let b : Node = make(log);
    if (log.n == 0) { eat(own b); }
}
"#,
    );
}

#[test]
fn test_own_move_of_a_call_result_in_a_skipped_branch() {
    assert_drop_count(
        "own_move_of_a_call_result_in_a_skipped_branch",
        1,
        r#"
fn eat(own n : Node) : void {}
fn make(log : Shared<Log>) : Node { return new Node(1, log); }
fn scenario(log : Shared<Log>) : void {
    let b : Node = make(log);
    if (log.n == 7) { eat(own b); }
}
"#,
    );
}

#[test]
fn test_own_move_of_a_call_result_in_a_skipped_branch_then_rebind_after_the_join() {
    assert_drop_count(
        "own_move_of_a_call_result_in_a_skipped_branch_then_rebind_after_the_join",
        2,
        r#"
fn eat(own n : Node) : void {}
fn make(log : Shared<Log>) : Node { return new Node(1, log); }
fn scenario(log : Shared<Log>) : void {
    var b : Node = make(log);
    if (log.n == 7) { eat(own b); }
    b = make(log);
}
"#,
    );
}

#[test]
fn test_own_move_in_one_arm_and_rebind_in_the_other_taken() {
    assert_drop_count(
        "own_move_in_one_arm_and_rebind_in_the_other_taken",
        1,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    if (log.n == 0) { eat(own a); } else { a = new Node(2, log); }
}
"#,
    );
}

#[test]
fn test_own_move_in_one_arm_and_rebind_in_the_other_skipped() {
    assert_drop_count(
        "own_move_in_one_arm_and_rebind_in_the_other_skipped",
        2,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    if (log.n == 7) { eat(own a); } else { a = new Node(2, log); }
}
"#,
    );
}

#[test]
fn test_own_move_on_one_iteration_of_a_loop_then_rebind() {
    assert_drop_count(
        "own_move_on_one_iteration_of_a_loop_then_rebind",
        2,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(0, log);
    for (i of 0..4) { if (i == 2) { eat(own a); a = new Node(10, log); } }
}
"#,
    );
}

#[test]
fn test_own_move_on_the_last_iteration_of_a_loop() {
    assert_drop_count(
        "own_move_on_the_last_iteration_of_a_loop",
        1,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    let a : Node = new Node(0, log);
    for (i of 0..3) { if (i == 2) { eat(own a); break; } }
}
"#,
    );
}

/// The callee that raises has taken the object, so the handler that resumes
/// past the call must not release it a second time.
#[test]
fn test_own_move_into_a_callee_that_raises_then_caught() {
    assert_drop_count(
        "own_move_into_a_callee_that_raises_then_caught",
        1,
        r#"
exception Boom extends RuntimeException { constructor(m : string) { super(m); } }
fn eatThenFail(own n : Node) : void ! Boom { throw Boom("x"); }
fn scenario(log : Shared<Log>) : void {
    let a : Node = new Node(1, log);
    if (log.n == 0) {
        try { eatThenFail(own a); } catch e : Boom { }
    }
}
"#,
    );
}

#[test]
fn test_own_move_skipped_before_a_try_releases_at_exit() {
    assert_drop_count(
        "own_move_skipped_before_a_try_releases_at_exit",
        1,
        r#"
exception Boom extends RuntimeException { constructor(m : string) { super(m); } }
fn eatThenFail(own n : Node) : void ! Boom { throw Boom("x"); }
fn scenario(log : Shared<Log>) : void {
    let a : Node = new Node(1, log);
    if (log.n == 7) {
        try { eatThenFail(own a); } catch e : Boom { }
    }
}
"#,
    );
}

#[test]
fn test_shared_with_two_handles_drops_once() {
    assert_drop_count(
        "shared_with_two_handles_drops_once",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    let a : Shared<Node> = share new Node(1, log);
    let b : Shared<Node> = a;
    let c : Shared<Node> = b;
}
"#,
    );
}

#[test]
fn test_weak_handle_does_not_keep_the_object() {
    assert_drop_count(
        "weak_handle_does_not_keep_the_object",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    let s : Shared<Node> = share new Node(1, log);
    let w = downgrade s;
}
"#,
    );
}

#[test]
fn test_weak_upgrade_after_the_last_strong_is_null() {
    assert_drop_count(
        "weak_upgrade_after_the_last_strong_is_null",
        1,
        r#"
fn probe(log : Shared<Log>) : Weak<Node> {
    let s : Shared<Node> = share new Node(1, log);
    return downgrade s;
}
fn scenario(log : Shared<Log>) : void {
    let w = probe(log);
    let back = upgrade w;
    if (back != null) { let extra : Node = new Node(0, log); }
}
"#,
    );
}

#[test]
fn test_array_of_objects_drops_each_slot() {
    assert_drop_count(
        "array_of_objects_drops_each_slot",
        5,
        r#"
fn scenario(log : Shared<Log>) : void {
    var xs : Node[] = new Node[5];
    for (i of 0..5) { xs[i as i64] = new Node(i, log); }
}
"#,
    );
}

#[test]
fn test_object_returned_from_a_factory_drops_at_the_caller() {
    assert_drop_count(
        "object_returned_from_a_factory_drops_at_the_caller",
        1,
        r#"
fn make(log : Shared<Log>) : Node { return new Node(1, log); }
fn scenario(log : Shared<Log>) : void { let a : Node = make(log); }
"#,
    );
}

#[test]
fn test_factory_chain_hands_the_object_up() {
    assert_drop_count(
        "factory_chain_hands_the_object_up",
        1,
        r#"
fn inner(log : Shared<Log>) : Node { return new Node(1, log); }
fn outer(log : Shared<Log>) : Node { let x : Node = inner(log); return x; }
fn scenario(log : Shared<Log>) : void { let a : Node = outer(log); }
"#,
    );
}

#[test]
fn test_explicit_drop_then_rebind_then_return() {
    assert_drop_count(
        "explicit_drop_then_rebind_then_return",
        2,
        r#"
fn remake(log : Shared<Log>) : Node {
    var a : Node = new Node(1, log);
    drop a;
    a = new Node(2, log);
    return a;
}
fn scenario(log : Shared<Log>) : void { let n : Node = remake(log); }
"#,
    );
}

#[test]
fn test_rebind_then_return_is_released_by_the_caller() {
    assert_drop_count(
        "rebind_then_return_is_released_by_the_caller",
        2,
        r#"
fn remake(log : Shared<Log>) : Node {
    var a : Node = new Node(1, log);
    a = new Node(2, log);
    return a;
}
fn scenario(log : Shared<Log>) : void { let n : Node = remake(log); }
"#,
    );
}

#[test]
fn test_own_parameter_is_dropped_by_the_callee() {
    assert_drop_count(
        "own_parameter_is_dropped_by_the_callee",
        1,
        r#"
fn take(own n : Node) : i32 { return n.v; }
fn scenario(log : Shared<Log>) : void { let a : Node = new Node(3, log); let v = take(own a); }
"#,
    );
}

#[test]
fn test_borrowed_parameter_is_dropped_by_the_caller() {
    assert_drop_count(
        "borrowed_parameter_is_dropped_by_the_caller",
        1,
        r#"
fn peek(n : Node) : i32 { return n.v; }
fn scenario(log : Shared<Log>) : void {
    let a : Node = new Node(3, log);
    let x = peek(a); let y = peek(a);
}
"#,
    );
}

#[test]
fn test_fresh_argument_to_a_borrowing_callee() {
    assert_drop_count(
        "fresh_argument_to_a_borrowing_callee",
        1,
        r#"
fn peek(n : Node) : i32 { return n.v; }
fn scenario(log : Shared<Log>) : void { let x = peek(new Node(3, log)); }
"#,
    );
}

#[test]
fn test_constructor_stores_a_fresh_object() {
    assert_drop_count(
        "constructor_stores_a_fresh_object",
        2,
        r#"
class Pair {
    a : Node; b : Node;
    constructor(own a : Node, own b : Node) { self.a = a; self.b = b; }
}
fn scenario(log : Shared<Log>) : void {
    let p : Pair = new Pair(new Node(1, log), new Node(2, log));
}
"#,
    );
}

#[test]
fn test_constructor_stores_a_local_object() {
    assert_drop_count(
        "constructor_stores_a_local_object",
        2,
        r#"
class Pair {
    a : Node; b : Node;
    constructor(own a : Node, own b : Node) { self.a = a; self.b = b; }
}
fn scenario(log : Shared<Log>) : void {
    let x : Node = new Node(1, log);
    let y : Node = new Node(2, log);
    let p : Pair = new Pair(own x, own y);
}
"#,
    );
}

#[test]
fn test_method_replacing_a_field_drops_the_old_value() {
    assert_drop_count(
        "method_replacing_a_field_drops_the_old_value",
        3,
        r#"
class Slot {
    cur : Node; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.cur = new Node(0, log); self.log = log; }
    pub fn replace(mut self, v : i32) : void { self.cur = new Node(v, self.log); }
}
fn scenario(log : Shared<Log>) : void {
    var s : Slot = new Slot(log);
    s.replace(1); s.replace(2);
}
"#,
    );
}

#[test]
fn test_nullable_field_never_set() {
    assert_drop_count(
        "nullable_field_never_set",
        0,
        r#"
class Maybe {
    pub cur : Node | null = null;
    constructor() {}
}
fn scenario(log : Shared<Log>) : void { let m : Maybe = new Maybe(); }
"#,
    );
}

#[test]
fn test_nullable_field_set_then_cleared() {
    assert_drop_count(
        "nullable_field_set_then_cleared",
        1,
        r#"
class Maybe {
    pub cur : Node | null = null;
    constructor() {}
}
fn scenario(log : Shared<Log>) : void {
    var m : Maybe = new Maybe();
    m.cur = new Node(1, log);
    m.cur = null;
}
"#,
    );
}

#[test]
fn test_nullable_field_set_and_kept() {
    assert_drop_count(
        "nullable_field_set_and_kept",
        1,
        r#"
class Maybe {
    pub cur : Node | null = null;
    constructor() {}
}
fn scenario(log : Shared<Log>) : void {
    var m : Maybe = new Maybe();
    m.cur = new Node(1, log);
}
"#,
    );
}

#[test]
fn test_exception_after_a_local_is_built() {
    assert_drop_count(
        "exception_after_a_local_is_built",
        1,
        r#"
exception Boom extends RuntimeException { constructor(m : string) { super(m); } }
fn risky(log : Shared<Log>) : void ! Boom {
    let a : Node = new Node(1, log);
    throw Boom("x");
}
fn scenario(log : Shared<Log>) : void {
    try { risky(log); } catch e : Boom { }
}
"#,
    );
}

#[test]
fn test_exception_between_two_locals() {
    assert_drop_count(
        "exception_between_two_locals",
        1,
        r#"
exception Boom extends RuntimeException { constructor(m : string) { super(m); } }
fn fail(n : i32) : i32 ! Boom { if (n > 0) { throw Boom("x"); } return n; }
fn risky(log : Shared<Log>) : void ! Boom {
    let a : Node = new Node(1, log);
    let k = fail(1);
    let b : Node = new Node(2, log);
}
fn scenario(log : Shared<Log>) : void {
    try { risky(log); } catch e : Boom { }
}
"#,
    );
}

#[test]
fn test_finally_runs_after_the_local_is_built() {
    assert_drop_count(
        "finally_runs_after_the_local_is_built",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    try {
        let a : Node = new Node(1, log);
    } finally {
        let b : Node = new Node(2, log);
    }
}
"#,
    );
}

#[test]
fn test_early_return_drops_every_live_local() {
    assert_drop_count(
        "early_return_drops_every_live_local",
        2,
        r#"
fn early(log : Shared<Log>, stop : bool) : i32 {
    let a : Node = new Node(1, log);
    let b : Node = new Node(2, log);
    if (stop) { return 1; }
    let c : Node = new Node(3, log);
    return 0;
}
fn scenario(log : Shared<Log>) : void { let r = early(log, true); }
"#,
    );
}

#[test]
fn test_break_out_of_a_loop_drops_the_iteration_local() {
    assert_drop_count(
        "break_out_of_a_loop_drops_the_iteration_local",
        3,
        r#"
fn scenario(log : Shared<Log>) : void {
    var i : i32 = 0;
    while (true) {
        let a : Node = new Node(i, log);
        if (i == 2) { break; }
        i = i + 1;
    }
}
"#,
    );
}

#[test]
fn test_continue_drops_the_iteration_local() {
    assert_drop_count(
        "continue_drops_the_iteration_local",
        5,
        r#"
fn scenario(log : Shared<Log>) : void {
    for (i of 0..5) {
        let a : Node = new Node(i, log);
        if (i % 2 == 0) { continue; }
    }
}
"#,
    );
}

#[test]
fn test_struct_holding_an_object() {
    assert_drop_count(
        "struct_holding_an_object",
        1,
        r#"
struct Wrap { node : Node; }
fn scenario(log : Shared<Log>) : void { let w : Wrap = Wrap { node: new Node(1, log) }; }
"#,
    );
}

#[test]
fn test_arraylist_of_shared_nodes() {
    assert_drop_count(
        "arraylist_of_shared_nodes",
        6,
        r#"
use std::collections::ArrayList;
fn scenario(log : Shared<Log>) : void {
    let l : ArrayList<Shared<Node>> = new ArrayList<Shared<Node>>();
    for (i of 0..6) { l.add(share new Node(i, log)); }
}
"#,
    );
}

#[test]
fn test_hashmap_of_shared_nodes() {
    assert_drop_count(
        "hashmap_of_shared_nodes",
        4,
        r#"
use std::collections::HashMap;
fn scenario(log : Shared<Log>) : void {
    let m : HashMap<i32, Shared<Node>> = new HashMap<i32, Shared<Node>>();
    for (i of 0..4) { m.put(i, share new Node(i, log)); }
}
"#,
    );
}

#[test]
fn test_hashmap_overwrite_drops_the_old_value() {
    assert_drop_count(
        "hashmap_overwrite_drops_the_old_value",
        3,
        r#"
use std::collections::HashMap;
fn scenario(log : Shared<Log>) : void {
    let m : HashMap<i32, Shared<Node>> = new HashMap<i32, Shared<Node>>();
    m.put(1, share new Node(1, log));
    m.put(1, share new Node(2, log));
    m.put(2, share new Node(3, log));
}
"#,
    );
}

#[test]
fn test_trait_typed_local_runs_the_class_drop() {
    assert_drop_count(
        "trait_typed_local_runs_the_class_drop",
        1,
        r#"
trait Shape { fn area(self) : i32; }
class Square : Shape {
    side : i32; log : Shared<Log>;
    constructor(s : i32, log : Shared<Log>) { self.side = s; self.log = log; }
    fn area(self) : i32 { return self.side * self.side; }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void { let s : Shape = new Square(3, log); let a = s.area(); }
"#,
    );
}

#[test]
fn test_match_arm_builds_an_object() {
    assert_drop_count(
        "match_arm_builds_an_object",
        1,
        r#"
enum Pick { Left, Right }
fn build(p : Pick, log : Shared<Log>) : Node {
    return match p {
        Pick::Left => new Node(1, log),
        Pick::Right => new Node(2, log),
    };
}
fn scenario(log : Shared<Log>) : void { let a : Node = build(Pick::Right, log); }
"#,
    );
}

#[test]
fn test_generic_box_of_an_object() {
    assert_drop_count(
        "generic_box_of_an_object",
        1,
        r#"
class Box<T> {
    item : T;
    constructor(own item : T) { self.item = item; }
}
fn scenario(log : Shared<Log>) : void { let b : Box<Node> = new Box<Node>(new Node(1, log)); }
"#,
    );
}

#[test]
fn test_async_fn_taking_an_object_leaves_its_release_to_the_caller() {
    assert_drop_count(
        "async_fn_taking_an_object",
        1,
        r#"
use std::concurrent::Async;

async fn readIt(n : Node) : i32 { await Async::sleep(0); return n.v; }
fn scenario(log : Shared<Log>) : void {
    let a : Node = new Node(5, log);
    let f = readIt(a);
    let v = await f;
}
"#,
    );
}

#[test]
fn test_spawned_task_takes_its_object_argument() {
    assert_drop_count(
        "spawned_task_takes_its_object_argument",
        1,
        r#"
fn readIt(n : Node) : i32 { return n.v; }
fn scenario(log : Shared<Log>) : void {
    let a : Node = new Node(5, log);
    let t = spawn readIt(a);
    let v = await t;
}
"#,
    );
}

#[test]
fn test_shared_cycle_broken_by_a_weak_edge() {
    assert_drop_count(
        "shared_cycle_broken_by_a_weak_edge",
        2,
        r#"
class Parent {
    pub child : Shared<Child> | null = null;
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
class Child {
    pub parent : Weak<Parent> | null = null;
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void {
    var p : Shared<Parent> = share new Parent(log);
    var c : Shared<Child> = share new Child(log);
    c.parent = downgrade p;
    p.child = c;
}
"#,
    );
}

#[test]
fn test_factory_called_in_a_loop() {
    assert_drop_count(
        "factory_called_in_a_loop",
        25,
        r#"
fn make(v : i32, log : Shared<Log>) : Node { return new Node(v, log); }
fn scenario(log : Shared<Log>) : void {
    for (i of 0..25) { let n : Node = make(i, log); }
}
"#,
    );
}

#[test]
fn test_own_parameter_never_read() {
    assert_drop_count(
        "own_parameter_never_read",
        1,
        r#"
fn ignore(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void { ignore(new Node(1, log)); }
"#,
    );
}

#[test]
fn test_own_parameter_handed_back() {
    assert_drop_count(
        "own_parameter_handed_back",
        1,
        r#"
fn pass(own n : Node) : Node { return n; }
fn scenario(log : Shared<Log>) : void { let a : Node = pass(new Node(1, log)); }
"#,
    );
}

#[test]
fn test_method_factory_on_self() {
    assert_drop_count(
        "method_factory_on_self",
        2,
        r#"
class Maker {
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    pub fn make(self, v : i32) : Node { return new Node(v, self.log); }
}
fn scenario(log : Shared<Log>) : void {
    let m : Maker = new Maker(log);
    let a : Node = m.make(1);
    let b : Node = m.make(2);
}
"#,
    );
}

#[test]
fn test_shared_array_drops_each_once() {
    assert_drop_count(
        "shared_array_drops_each_once",
        3,
        r#"
fn scenario(log : Shared<Log>) : void {
    var xs : Shared<Node>[] = new Shared<Node>[3];
    for (i of 0..3) { xs[i as i64] = share new Node(i, log); }
}
"#,
    );
}

#[test]
fn test_shared_array_sharing_one_node() {
    assert_drop_count(
        "shared_array_sharing_one_node",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    let n : Shared<Node> = share new Node(1, log);
    var xs : Shared<Node>[] = new Shared<Node>[3];
    for (i of 0..3) { xs[i as i64] = n; }
}
"#,
    );
}

#[test]
fn test_object_rebuilt_in_both_branches() {
    assert_drop_count(
        "object_rebuilt_in_both_branches",
        3,
        r#"
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(0, log);
    if (log.n == 0) { a = new Node(1, log); } else { a = new Node(2, log); }
    a = new Node(3, log);
}
"#,
    );
}

#[test]
fn test_struct_with_a_shared_and_an_owned_object() {
    assert_drop_count(
        "struct_with_a_shared_and_an_owned_object",
        2,
        r#"
struct Duo { owned : Node; shared : Shared<Node>; }
fn scenario(log : Shared<Log>) : void {
    let s : Shared<Node> = share new Node(2, log);
    let d : Duo = Duo { owned: new Node(1, log), shared: s };
}
"#,
    );
}

#[test]
fn test_owned_factory_result_discarded() {
    assert_drop_count(
        "owned_factory_result_discarded",
        3,
        r#"
fn make(log : Shared<Log>) : Node { return new Node(1, log); }
fn scenario(log : Shared<Log>) : void { make(log); make(log); make(log); }
"#,
    );
}

#[test]
fn test_scratch_array_beside_objects_built_in_a_loop() {
    assert_drop_count(
        "scratch_array_beside_objects_built_in_a_loop",
        20,
        r#"
fn scratch(n : i64) : i64 {
    var buf : i64[] = new i64[n];
    var j : i64 = 0;
    while (j < n) { buf[j] = j; j = j + 1; }
    return buf[n - 1];
}
fn scenario(log : Shared<Log>) : void {
    var acc : i64 = 0;
    for (i of 0..20) {
        let a : Node = new Node(i, log);
        acc = acc + scratch(8 + (i as i64));
    }
}
"#,
    );
}

#[test]
fn test_object_lent_to_a_reader_each_iteration() {
    assert_drop_count(
        "object_lent_to_a_reader_each_iteration",
        50,
        r#"
fn peek(n : Node) : i32 { return n.v; }
fn scenario(log : Shared<Log>) : void {
    for (i of 0..50) {
        let a : Node = new Node(i, log);
        let x = peek(a);
    }
}
"#,
    );
}

#[test]
fn test_lent_objects_drop_at_the_end_of_their_own_iteration() {
    assert_drop_count(
        "lent_objects_drop_at_the_end_of_their_own_iteration",
        123,
        r#"
fn read(t : Tag) : i32 { return t.v; }
fn scenario(log : Shared<Log>) : void {
    for (i of 1..4) {
        let t : Tag = new Tag(i, log);
        let x = read(t);
    }
}
"#,
    );
}

#[test]
fn test_scratch_array_and_object_lent_in_the_same_iteration() {
    assert_drop_count(
        "scratch_array_and_object_lent_in_the_same_iteration",
        30,
        r#"
fn sum_of(xs : i64[]) : i64 {
    let len : i64 = xs.length;
    var sum : i64 = 0;
    var j : i64 = 0;
    while (j < len) { sum = sum + xs[j]; j = j + 1; }
    return sum;
}
fn peek(n : Node) : i32 { return n.v; }
fn scenario(log : Shared<Log>) : void {
    var acc : i64 = 0;
    for (i of 0..30) {
        let n : i64 = 4 + (i as i64);
        var buf : i64[] = new i64[n];
        var j : i64 = 0;
        while (j < n) { buf[j] = j; j = j + 1; }
        let a : Node = new Node(i, log);
        acc = acc + sum_of(buf) + (peek(a) as i64);
    }
}
"#,
    );
}

#[test]
fn test_caught_exception_in_a_loop_with_scratch_array_and_object() {
    assert_drop_count(
        "caught_exception_in_a_loop_with_scratch_array_and_object",
        12,
        r#"
exception Boom extends RuntimeException { constructor(m : string) { super(m); } }
fn check(k : i64) : i64 ! Boom { if (k % 2 == 0) { throw Boom("x"); } return k; }
fn scenario(log : Shared<Log>) : void {
    for (i of 0..12) {
        let a : Node = new Node(i, log);
        var buf : i64[] = new i64[4 + (i as i64)];
        buf[0] = i as i64;
        try { let c = check(buf[0]); } catch e : Boom { buf[1] = 5; }
    }
}
"#,
    );
}

/// An `own` constructor parameter handed to a thread outlives the constructor:
/// the frame must not release it while the worker reads it. The object is not
/// yet transferred to the worker, so only the absence of a crash is asked, not
/// a balanced count.
#[test]
fn test_own_constructor_parameter_handed_to_a_thread_outlives_the_constructor() {
    let source = r#"
use std::concurrent::{CountDownLatch, Thread};
use std::lang::{IllegalStateException, InterruptedException};

class Kernel { pub value : i32 = 0; }

fn work(done : CountDownLatch, mut k : Kernel) : void {
    k.value = 1;
    done.countDown();
}

class Pool {
    done : CountDownLatch;
    constructor(own k : Kernel) {
        self.done = new CountDownLatch(1);
        try { Thread::run(work, self.done, mut k); } catch e : IllegalStateException {}
    }
    pub fn waitFor(self) : void {
        try { self.done.waitFor(); } catch e : InterruptedException {}
    }
}

fn viaPool() : void {
    let k : Kernel = new Kernel();
    let p : Pool = new Pool(own k);
    p.waitFor();
}

fn main() : i32 {
    for (turn of 0..10) { viaPool(); }
    return 0;
}
"#;
    let tag = "own_constructor_parameter_handed_to_a_thread";
    let (code, stderr) =
        build_source_and_run_at(source, AllocCounter::Uncounted, tag, OptLevel::O0);
    assert_eq!(
        code,
        Some(0),
        "{tag}: the worker reads an object the constructor released\n{stderr}"
    );
}

#[test]
fn test_nested_loops_each_with_a_scratch_array_and_an_object() {
    assert_drop_count(
        "nested_loops_each_with_a_scratch_array_and_an_object",
        16,
        r#"
fn scenario(log : Shared<Log>) : void {
    var acc : i64 = 0;
    for (i of 0..4) {
        let outer : Node = new Node(i, log);
        var big : i64[] = new i64[6 + (i as i64)];
        big[0] = 1;
        for (k of 0..3) {
            let inner : Node = new Node(k, log);
            var small : i64[] = new i64[3 + (k as i64)];
            small[0] = 2;
            acc = acc + big[0] + small[0];
        }
    }
}
"#,
    );
}

#[test]
fn test_array_slot_overwrite_drops_the_old_object() {
    assert_drop_count(
        "array_slot_overwrite_drops_the_old_object",
        6,
        r#"
fn scenario(log : Shared<Log>) : void {
    var xs : Node[] = new Node[5];
    for (i of 0..5) { xs[i as i64] = new Node(i, log); }
    xs[0] = new Node(10, log);
}
"#,
    );
}

/// The two declarers and the trait every `Shape[]` scenario below shares.
const SHAPES: &str = r#"
trait Shape { fn area(self) : i32; }
class Sq : Shape {
    side : i32; log : Shared<Log>;
    constructor(s : i32, log : Shared<Log>) { self.side = s; self.log = log; }
    fn area(self) : i32 { return self.side * self.side; }
    drop() { self.log.n = self.log.n + 1; }
}
class Tri : Shape {
    base : i32; log : Shared<Log>;
    constructor(b : i32, log : Shared<Log>) { self.base = b; self.log = log; }
    fn area(self) : i32 { return self.base; }
    drop() { self.log.n = self.log.n + 1; }
}
"#;

#[test]
fn test_trait_array_runs_every_drop() {
    let scenario = format!(
        "{SHAPES}
fn scenario(log : Shared<Log>) : void {{
    let a : Sq = new Sq(1, log);
    let b : Tri = new Tri(2, log);
    let c : Sq = new Sq(3, log);
    let all : Shape[] = [a, b, c];
    let first = all[0].area();
}}
"
    );
    assert_drop_count("trait_array_runs_every_drop", 3, &scenario);
}

#[test]
fn test_concrete_object_array_literal_keeps_its_drop_count() {
    let scenario = format!(
        "{SHAPES}
fn scenario(log : Shared<Log>) : void {{
    let a : Sq = new Sq(1, log);
    let b : Sq = new Sq(2, log);
    let c : Sq = new Sq(3, log);
    let all : Sq[] = [a, b, c];
    let first = all[0].area();
}}
"
    );
    assert_drop_count(
        "concrete_object_array_literal_keeps_its_drop_count",
        3,
        &scenario,
    );
}

/// A method returning a field must not stop the field's displaced value from
/// being released: six `Node`s are built and every one is dropped, the four
/// displaced by `refill` and the two the holder still owns.
#[test]
fn test_field_returned_by_an_accessor_is_released_when_reassigned() {
    assert_drop_count(
        "field_returned_by_an_accessor_is_released_when_reassigned",
        6,
        r#"
class Hold {
    kept : Node;
    out : Node;
    constructor(v : i32, log : Shared<Log>) {
        self.kept = new Node(v, log);
        self.out = new Node(v + 1, log);
    }
    pub fn output(self) : Node { return self.out; }
    pub fn refill(mut self, v : i32, log : Shared<Log>) : void {
        self.kept = new Node(v, log);
        self.out = new Node(v + 1, log);
    }
}

fn scenario(log : Shared<Log>) : void {
    var h : Hold = new Hold(1, log);
    h.refill(10, log);
    h.refill(20, log);
    let seen : i32 = h.output().v;
}
"#,
    );
}

#[test]
fn test_own_move_of_an_alias_in_a_taken_branch() {
    assert_drop_count(
        "own_move_of_an_alias_in_a_taken_branch",
        1,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    let a : Node = new Node(1, log);
    let b : Node = a;
    if (log.n == 0) { eat(own b); }
}
"#,
    );
}

#[test]
fn test_own_move_of_an_alias_in_a_skipped_branch() {
    assert_drop_count(
        "own_move_of_an_alias_in_a_skipped_branch",
        1,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    let a : Node = new Node(1, log);
    let b : Node = a;
    if (log.n == 7) { eat(own b); }
}
"#,
    );
}

#[test]
fn test_own_move_of_the_source_of_an_alias_in_a_skipped_branch() {
    assert_drop_count(
        "own_move_of_the_source_of_an_alias_in_a_skipped_branch",
        1,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    let a : Node = new Node(1, log);
    let b : Node = a;
    if (log.n == 7) { eat(own a); }
}
"#,
    );
}

#[test]
fn test_own_move_of_a_chained_alias_in_a_taken_branch() {
    assert_drop_count(
        "own_move_of_a_chained_alias_in_a_taken_branch",
        1,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    let a : Node = new Node(1, log);
    let b : Node = a;
    let c : Node = b;
    if (log.n == 0) { eat(own c); }
}
"#,
    );
}

#[test]
fn test_own_move_of_a_chained_alias_in_a_skipped_branch() {
    assert_drop_count(
        "own_move_of_a_chained_alias_in_a_skipped_branch",
        1,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    let a : Node = new Node(1, log);
    let b : Node = a;
    let c : Node = b;
    if (log.n == 7) { eat(own c); }
}
"#,
    );
}

#[test]
fn test_own_move_of_an_alias_declared_in_the_branch_in_a_taken_branch() {
    assert_drop_count(
        "own_move_of_an_alias_declared_in_the_branch_in_a_taken_branch",
        1,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    let a : Node = new Node(1, log);
    if (log.n == 0) { let b : Node = a; eat(own b); }
}
"#,
    );
}

#[test]
fn test_own_move_of_an_alias_declared_in_the_branch_in_a_skipped_branch() {
    assert_drop_count(
        "own_move_of_an_alias_declared_in_the_branch_in_a_skipped_branch",
        1,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    let a : Node = new Node(1, log);
    if (log.n == 7) { let b : Node = a; eat(own b); }
}
"#,
    );
}

#[test]
fn test_own_move_into_own_store_in_one_arm_taken() {
    assert_drop_count(
        "own_move_into_own_store_in_one_arm_taken",
        1,
        r#"
fn eat(own n : Node) : void {}
fn grow(own old : Node, log : Shared<Log>) : Node { return new Node(old.v + 1, log); }
fn scenario(log : Shared<Log>) : void {
    var b : Node = new Node(1, log);
    if (log.n == 0) { eat(own b); } else { b = grow(own b, log); }
}
"#,
    );
}

#[test]
fn test_own_move_into_own_store_in_one_arm_skipped() {
    assert_drop_count(
        "own_move_into_own_store_in_one_arm_skipped",
        2,
        r#"
fn eat(own n : Node) : void {}
fn grow(own old : Node, log : Shared<Log>) : Node { return new Node(old.v + 1, log); }
fn scenario(log : Shared<Log>) : void {
    var b : Node = new Node(1, log);
    if (log.n == 7) { eat(own b); } else { b = grow(own b, log); }
}
"#,
    );
}

#[test]
fn test_own_move_into_own_store_under_a_condition_taken() {
    assert_drop_count(
        "own_move_into_own_store_under_a_condition_taken",
        2,
        r#"
fn grow(own old : Node, log : Shared<Log>) : Node { return new Node(old.v + 1, log); }
fn scenario(log : Shared<Log>) : void {
    var b : Node = new Node(1, log);
    if (log.n == 0) { b = grow(own b, log); }
}
"#,
    );
}

#[test]
fn test_own_move_into_own_store_in_a_loop() {
    assert_drop_count(
        "own_move_into_own_store_in_a_loop",
        4,
        r#"
fn grow(own old : Node, log : Shared<Log>) : Node { return new Node(old.v + 1, log); }
fn scenario(log : Shared<Log>) : void {
    var b : Node = new Node(1, log);
    for (i of 0..3) { b = grow(own b, log); }
}
"#,
    );
}

#[test]
fn test_own_move_of_an_alias_set_with_a_store_taken() {
    assert_drop_count(
        "own_move_of_an_alias_set_with_a_store_taken",
        1,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    let b : Node = a;
    if (log.n == 0) { eat(own b); return; }
    a = new Node(2, log);
}
"#,
    );
}

#[test]
fn test_own_move_of_an_alias_set_with_a_store_skipped() {
    assert_drop_count(
        "own_move_of_an_alias_set_with_a_store_skipped",
        2,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    let b : Node = a;
    if (log.n == 7) { eat(own b); return; }
    a = new Node(2, log);
}
"#,
    );
}

#[test]
fn test_own_move_of_an_alias_set_with_a_store_before_the_move() {
    assert_drop_count(
        "own_move_of_an_alias_set_with_a_store_before_the_move",
        2,
        r#"
fn eat(own n : Node) : void {}
fn scenario(log : Shared<Log>) : void {
    var a : Node = new Node(1, log);
    let b : Node = a;
    a = new Node(2, log);
    if (log.n == 0) { eat(own b); }
}
"#,
    );
}

#[test]
fn test_explicit_drop_through_an_alias_in_a_taken_branch() {
    assert_drop_count(
        "explicit_drop_through_an_alias_in_a_taken_branch",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    let a : Node = new Node(1, log);
    let b : Node = a;
    if (log.n == 0) { drop b; return; }
}
"#,
    );
}

#[test]
fn test_explicit_drop_through_an_alias_in_a_skipped_branch() {
    assert_drop_count(
        "explicit_drop_through_an_alias_in_a_skipped_branch",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    let a : Node = new Node(1, log);
    let b : Node = a;
    if (log.n == 7) { drop b; return; }
}
"#,
    );
}

#[test]
fn test_own_move_through_a_constructor_on_one_path_releases_on_the_other() {
    assert_drop_count(
        "own_move_through_a_constructor_on_one_path_releases_on_the_other",
        2,
        r#"
class Box {
    pub inner : Node;
    constructor(own inner : Node) { self.inner = inner; }
}
fn keep(own b : Box) : i32 { return b.inner.v; }
fn once(log : Shared<Log>, take : bool) : i32 {
    let a : Node = new Node(1, log);
    var r : i32 = 0;
    if (take) {
        let b : Box = new Box(own a);
        r = keep(own b);
    }
    return r;
}
fn scenario(log : Shared<Log>) : void {
    let x : i32 = once(log, true) + once(log, false);
}
"#,
    );
}

#[test]
fn test_share_on_one_path_releases_on_the_other() {
    assert_drop_count(
        "share_on_one_path_releases_on_the_other",
        2,
        r#"
fn once(log : Shared<Log>, take : bool) : i32 {
    let a : Node = new Node(1, log);
    var r : i32 = 0;
    if (take) {
        let s : Shared<Node> = share a;
        r = s.v;
    }
    return r;
}
fn scenario(log : Shared<Log>) : void {
    let x : i32 = once(log, true) + once(log, false);
}
"#,
    );
}

/// The two fields of a struct literal that takes one over and carries the other.
const TWO_NODES: &str = "struct Two { a : Node; b : Node; }
fn keep(v : i32, log : Shared<Log>) : Node { return new Node(v, log); }
";

#[test]
fn test_struct_literal_taking_one_field_and_carrying_another() {
    // `a` is the literal's to release, `b` stays `named`'s: one drop each.
    assert_drop_count(
        "struct_literal_taking_one_field_and_carrying_another",
        2,
        &format!(
            "{TWO_NODES}
fn scenario(log : Shared<Log>) : void {{
    let named : Node = new Node(1, log);
    let two : Two = Two {{ a: new Node(2, log), b: named }};
}}
"
        ),
    );
}

#[test]
fn test_store_into_a_field_a_literal_carried_never_releases_twice() {
    // The store displaces `named`'s value, which `named` releases itself; the
    // value stored in its place is the struct's, released by its destructor.
    assert_drop_count(
        "store_into_a_field_a_literal_carried",
        3,
        &format!(
            "{TWO_NODES}
fn scenario(log : Shared<Log>) : void {{
    let named : Node = keep(1, log);
    var two : Two = Two {{ a: new Node(2, log), b: named }};
    two.b = new Node(3, log);
}}
"
        ),
    );
}

#[test]
fn test_store_into_a_field_a_literal_carried_from_a_borrowed_parameter_never_releases_twice() {
    // The caller owns the parameter: the literal may carry it, and a store into
    // the field that holds it must not release it. The stored value is the
    // struct's, released by its destructor.
    assert_drop_count(
        "store_into_a_field_a_literal_carried_from_a_parameter",
        3,
        &format!(
            "{TWO_NODES}
fn carry(log : Shared<Log>, named : Node) : void {{
    var two : Two = Two {{ a: new Node(2, log), b: named }};
    two.b = new Node(3, log);
}}
fn scenario(log : Shared<Log>) : void {{
    let n : Node = new Node(1, log);
    carry(log, n);
}}
"
        ),
    );
}

#[test]
fn test_store_into_a_field_a_literal_carried_on_one_path_releases_once() {
    // The field holds `named`'s value on the path that skips the store and the
    // stored one on the other: the exit tells them apart by the field's flag.
    assert_drop_count(
        "store_into_a_field_a_literal_carried_on_one_path",
        5,
        &format!(
            "{TWO_NODES}
fn once(log : Shared<Log>, take : bool) : void {{
    let named : Node = keep(1, log);
    var two : Two = Two {{ a: new Node(2, log), b: named }};
    if (take) {{ two.b = new Node(3, log); }}
}}
fn scenario(log : Shared<Log>) : void {{
    once(log, true);
    once(log, false);
}}
"
        ),
    );
}

#[test]
fn test_object_returned_out_of_a_field_of_a_local_holder_releases_once() {
    // The field is emptied before the holder is released, and the caller
    // releases the object it was handed: one drop each, nothing left over.
    assert_drop_count(
        "object_returned_out_of_a_field_of_a_local_holder",
        2,
        r#"
class Branch {
    pub leaf : Node;
    constructor(own l : Node) { self.leaf = l; }
}
fn viaName(log : Shared<Log>) : Node {
    let b : Branch = new Branch(new Node(1, log));
    let t : Node = b.leaf;
    return t;
}
fn bare(log : Shared<Log>) : Node {
    let b : Branch = new Branch(new Node(2, log));
    return b.leaf;
}
fn scenario(log : Shared<Log>) : void {
    let p : Node = viaName(log);
    let q : Node = bare(log);
}
"#,
    );
}
