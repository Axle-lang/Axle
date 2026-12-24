//! `Shared<T>` and `Weak<T>` handles in every position a count can travel.
//!
//! Aliases, reassignments, fields (plain and nullable), arrays, collections,
//! constructor arguments, returns, branching values (`?:`, `match`, a block
//! arm), discarded results, weak back edges, trees and launches. Each program
//! counts its `drop()` calls through a shared log, so a count raised without its
//! release is a missing drop and a release without its count an early or a
//! second one; a double release aborts on the runtime's underflow guard.

use axle_codegen::OptLevel;

use super::alloc_stats::tally_at;
use super::drop_support::assert_drop_count;

#[test]
fn test_sh_fresh_local_drops_once() {
    assert_drop_count(
        "sh_fresh_local_drops_once",
        1,
        r#"
fn scenario(log : Shared<Log>) : void { let a : Shared<Node> = share new Node(1, log); }
"#,
    );
}

#[test]
fn test_sh_share_of_an_owned_local() {
    assert_drop_count(
        "sh_share_of_an_owned_local",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    let o : Node = new Node(1, log);
    let s : Shared<Node> = share o;
}
"#,
    );
}

#[test]
fn test_sh_five_aliases_one_drop() {
    assert_drop_count(
        "sh_five_aliases_one_drop",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    let a : Shared<Node> = share new Node(1, log);
    let b = a; let c = b; let d = c; let e = d;
}
"#,
    );
}

#[test]
fn test_sh_aliases_in_nested_blocks() {
    assert_drop_count(
        "sh_aliases_in_nested_blocks",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    let a : Shared<Node> = share new Node(1, log);
    { let b = a; { let c = b; { let d = c; } } }
}
"#,
    );
}

#[test]
fn test_sh_last_handle_in_an_inner_block_drops_there() {
    assert_drop_count(
        "sh_last_handle_in_an_inner_block_drops_there",
        21,
        r#"
fn scenario(log : Shared<Log>) : void {
    let a : Tag = new Tag(1, log);
    { let s : Shared<Tag> = share new Tag(2, log); let t = s; }
}
"#,
    );
}

#[test]
fn test_sh_reassigned_handle_releases_the_old_object() {
    assert_drop_count(
        "sh_reassigned_handle_releases_the_old_object",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    var a : Shared<Node> = share new Node(1, log);
    a = share new Node(2, log);
}
"#,
    );
}

#[test]
fn test_sh_reassigned_handle_with_an_alias_keeps_the_old_object() {
    assert_drop_count(
        "sh_reassigned_handle_with_an_alias_keeps_the_old_object",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    var a : Shared<Node> = share new Node(1, log);
    let keep = a;
    a = share new Node(2, log);
}
"#,
    );
}

#[test]
fn test_sh_handle_rebound_in_a_loop() {
    assert_drop_count(
        "sh_handle_rebound_in_a_loop",
        6,
        r#"
fn scenario(log : Shared<Log>) : void {
    var a : Shared<Node> = share new Node(0, log);
    for (i of 0..5) { a = share new Node(i, log); }
}
"#,
    );
}

#[test]
fn test_sh_fresh_handle_per_iteration() {
    assert_drop_count(
        "sh_fresh_handle_per_iteration",
        7,
        r#"
fn scenario(log : Shared<Log>) : void {
    for (i of 0..7) { let a : Shared<Node> = share new Node(i, log); let b = a; }
}
"#,
    );
}

#[test]
fn test_sh_borrowed_parameter_read() {
    assert_drop_count(
        "sh_borrowed_parameter_read",
        1,
        r#"
fn peek(s : Shared<Node>) : i32 { return s.v; }
fn scenario(log : Shared<Log>) : void {
    let a : Shared<Node> = share new Node(4, log);
    let x = peek(a); let y = peek(a);
}
"#,
    );
}

#[test]
fn test_sh_parameter_aliased_inside_the_callee() {
    assert_drop_count(
        "sh_parameter_aliased_inside_the_callee",
        1,
        r#"
fn alias(s : Shared<Node>) : i32 { let t = s; let u = t; return u.v; }
fn scenario(log : Shared<Log>) : void { let a : Shared<Node> = share new Node(4, log); let x = alias(a); }
"#,
    );
}

#[test]
fn test_sh_parameter_returned() {
    assert_drop_count(
        "sh_parameter_returned",
        1,
        r#"
fn back(s : Shared<Node>) : Shared<Node> { return s; }
fn scenario(log : Shared<Log>) : void {
    let a : Shared<Node> = share new Node(4, log);
    let b = back(a);
    let c = back(back(b));
}
"#,
    );
}

#[test]
fn test_sh_fresh_argument_to_a_borrowing_callee() {
    assert_drop_count(
        "sh_fresh_argument_to_a_borrowing_callee",
        1,
        r#"
fn peek(s : Shared<Node>) : i32 { return s.v; }
fn scenario(log : Shared<Log>) : void { let x = peek(share new Node(1, log)); }
"#,
    );
}

#[test]
fn test_sh_factory_returns_a_fresh_handle() {
    assert_drop_count(
        "sh_factory_returns_a_fresh_handle",
        1,
        r#"
fn make(log : Shared<Log>) : Shared<Node> { return share new Node(1, log); }
fn scenario(log : Shared<Log>) : void { let a = make(log); }
"#,
    );
}

#[test]
fn test_sh_factory_result_discarded() {
    assert_drop_count(
        "sh_factory_result_discarded",
        3,
        r#"
fn make(log : Shared<Log>) : Shared<Node> { return share new Node(1, log); }
fn scenario(log : Shared<Log>) : void { make(log); make(log); make(log); }
"#,
    );
}

#[test]
fn test_sh_factory_chain_through_locals() {
    assert_drop_count(
        "sh_factory_chain_through_locals",
        1,
        r#"
fn inner(log : Shared<Log>) : Shared<Node> { let s : Shared<Node> = share new Node(1, log); return s; }
fn outer(log : Shared<Log>) : Shared<Node> { let t = inner(log); let u = t; return u; }
fn scenario(log : Shared<Log>) : void { let a = outer(log); }
"#,
    );
}

#[test]
fn test_sh_field_of_an_owner() {
    assert_drop_count(
        "sh_field_of_an_owner",
        1,
        r#"
class Holder { node : Shared<Node>; constructor(n : Shared<Node>) { self.node = n; } }
fn scenario(log : Shared<Log>) : void { let h : Holder = new Holder(share new Node(1, log)); }
"#,
    );
}

#[test]
fn test_sh_field_shared_by_three_owners() {
    assert_drop_count(
        "sh_field_shared_by_three_owners",
        1,
        r#"
class Holder { node : Shared<Node>; constructor(n : Shared<Node>) { self.node = n; } }
fn scenario(log : Shared<Log>) : void {
    let n : Shared<Node> = share new Node(1, log);
    let a : Holder = new Holder(n); let b : Holder = new Holder(n); let c : Holder = new Holder(n);
}
"#,
    );
}

#[test]
fn test_sh_field_outlives_the_local_it_came_from() {
    assert_drop_count(
        "sh_field_outlives_the_local_it_came_from",
        12,
        r#"
class Holder { node : Shared<Tag>; constructor(n : Shared<Tag>) { self.node = n; } }
fn build(log : Shared<Log>) : Holder {
    let n : Shared<Tag> = share new Tag(2, log);
    return new Holder(n);
}
fn scenario(log : Shared<Log>) : void {
    let h : Holder = build(log);
    let t : Tag = new Tag(1, log);
}
"#,
    );
}

#[test]
fn test_sh_field_reassigned_releases_the_old_handle() {
    assert_drop_count(
        "sh_field_reassigned_releases_the_old_handle",
        3,
        r#"
class Slot {
    cur : Shared<Node>; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.cur = share new Node(0, log); self.log = log; }
    pub fn set(mut self, v : i32) : void { self.cur = share new Node(v, self.log); }
}
fn scenario(log : Shared<Log>) : void { var s : Slot = new Slot(log); s.set(1); s.set(2); }
"#,
    );
}

#[test]
fn test_sh_field_reassigned_to_an_outside_alias() {
    assert_drop_count(
        "sh_field_reassigned_to_an_outside_alias",
        2,
        r#"
class Slot {
    pub cur : Shared<Node>;
    constructor(n : Shared<Node>) { self.cur = n; }
}
fn scenario(log : Shared<Log>) : void {
    let first : Shared<Node> = share new Node(1, log);
    let second : Shared<Node> = share new Node(2, log);
    var s : Slot = new Slot(first);
    s.cur = second;
}
"#,
    );
}

#[test]
fn test_sh_field_read_into_a_local_after_the_owner_dies() {
    assert_drop_count(
        "sh_field_read_into_a_local_after_the_owner_dies",
        1,
        r#"
class Holder { pub node : Shared<Node>; constructor(n : Shared<Node>) { self.node = n; } }
fn grab(log : Shared<Log>) : Shared<Node> {
    let h : Holder = new Holder(share new Node(1, log));
    return h.node;
}
fn scenario(log : Shared<Log>) : void { let n = grab(log); let v = n.v; }
"#,
    );
}

#[test]
fn test_sh_field_copied_between_two_owners() {
    assert_drop_count(
        "sh_field_copied_between_two_owners",
        1,
        r#"
class Holder { pub node : Shared<Node>; constructor(n : Shared<Node>) { self.node = n; } }
fn scenario(log : Shared<Log>) : void {
    let a : Holder = new Holder(share new Node(1, log));
    let b : Holder = new Holder(a.node);
}
"#,
    );
}

#[test]
fn test_sh_owner_with_drop_holding_a_handle() {
    assert_drop_count(
        "sh_owner_with_drop_holding_a_handle",
        2,
        r#"
class Holder {
    node : Shared<Node>; log : Shared<Log>;
    constructor(n : Shared<Node>, log : Shared<Log>) { self.node = n; self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void { let h : Holder = new Holder(share new Node(1, log), log); }
"#,
    );
}

#[test]
fn test_sh_shared_owner_holding_a_shared_node() {
    assert_drop_count(
        "sh_shared_owner_holding_a_shared_node",
        2,
        r#"
class Holder {
    node : Shared<Node>; log : Shared<Log>;
    constructor(n : Shared<Node>, log : Shared<Log>) { self.node = n; self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void {
    let h : Shared<Holder> = share new Holder(share new Node(1, log), log);
    let g = h;
}
"#,
    );
}

#[test]
fn test_sh_shared_owner_holding_an_owned_node() {
    assert_drop_count(
        "sh_shared_owner_holding_an_owned_node",
        2,
        r#"
class Holder {
    node : Node; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.node = new Node(1, log); self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void {
    let h : Shared<Holder> = share new Holder(log);
    let g = h; let k = g;
}
"#,
    );
}

#[test]
fn test_sh_array_of_fresh_handles() {
    assert_drop_count(
        "sh_array_of_fresh_handles",
        4,
        r#"
fn scenario(log : Shared<Log>) : void {
    var xs : Shared<Node>[] = new Shared<Node>[4];
    for (i of 0..4) { xs[i as i64] = share new Node(i, log); }
}
"#,
    );
}

#[test]
fn test_sh_array_slots_alias_two_nodes() {
    assert_drop_count(
        "sh_array_slots_alias_two_nodes",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    let a : Shared<Node> = share new Node(1, log);
    let b : Shared<Node> = share new Node(2, log);
    var xs : Shared<Node>[] = new Shared<Node>[4];
    xs[0] = a; xs[1] = b; xs[2] = a; xs[3] = b;
}
"#,
    );
}

#[test]
fn test_sh_array_slot_overwritten() {
    assert_drop_count(
        "sh_array_slot_overwritten",
        5,
        r#"
fn scenario(log : Shared<Log>) : void {
    var xs : Shared<Node>[] = new Shared<Node>[3];
    for (i of 0..3) { xs[i as i64] = share new Node(i, log); }
    xs[0] = share new Node(10, log);
    xs[1] = share new Node(11, log);
}
"#,
    );
}

#[test]
fn test_sh_array_element_read_into_a_local() {
    assert_drop_count(
        "sh_array_element_read_into_a_local",
        3,
        r#"
fn scenario(log : Shared<Log>) : void {
    var xs : Shared<Node>[] = new Shared<Node>[3];
    for (i of 0..3) { xs[i as i64] = share new Node(i, log); }
    let first = xs[0];
    let again = xs[0];
}
"#,
    );
}

#[test]
fn test_sh_array_returned_from_a_function() {
    assert_drop_count(
        "sh_array_returned_from_a_function",
        3,
        r#"
fn build(log : Shared<Log>) : Shared<Node>[] {
    var xs : Shared<Node>[] = new Shared<Node>[3];
    for (i of 0..3) { xs[i as i64] = share new Node(i, log); }
    return xs;
}
fn scenario(log : Shared<Log>) : void { let xs = build(log); }
"#,
    );
}

#[test]
fn test_sh_array_field_of_an_owner() {
    assert_drop_count(
        "sh_array_field_of_an_owner",
        3,
        r#"
class Pool {
    items : Shared<Node>[];
    constructor(log : Shared<Log>) {
        self.items = new Shared<Node>[3];
        for (i of 0..3) { self.items[i as i64] = share new Node(i, log); }
    }
}
fn scenario(log : Shared<Log>) : void { let p : Pool = new Pool(log); }
"#,
    );
}

#[test]
fn test_sh_arraylist_aliasing_one_node() {
    assert_drop_count(
        "sh_arraylist_aliasing_one_node",
        1,
        r#"
use std::collections::ArrayList;
fn scenario(log : Shared<Log>) : void {
    let n : Shared<Node> = share new Node(1, log);
    let l : ArrayList<Shared<Node>> = new ArrayList<Shared<Node>>();
    for (i of 0..5) { l.add(n); }
}
"#,
    );
}

#[test]
fn test_sh_arraylist_grows_past_its_capacity() {
    assert_drop_count(
        "sh_arraylist_grows_past_its_capacity",
        40,
        r#"
use std::collections::ArrayList;
fn scenario(log : Shared<Log>) : void {
    let l : ArrayList<Shared<Node>> = new ArrayList<Shared<Node>>();
    for (i of 0..40) { l.add(share new Node(i, log)); }
}
"#,
    );
}

#[test]
fn test_sh_arraylist_get_does_not_steal() {
    assert_drop_count(
        "sh_arraylist_get_does_not_steal",
        3,
        r#"
use std::collections::ArrayList;
fn scenario(log : Shared<Log>) : void {
    let l : ArrayList<Shared<Node>> = new ArrayList<Shared<Node>>();
    for (i of 0..3) { l.add(share new Node(i, log)); }
    let a = l.get(0); let b = l.get(0); let c = l.get(2);
}
"#,
    );
}

#[test]
fn test_sh_hashmap_values_aliasing_one_node() {
    assert_drop_count(
        "sh_hashmap_values_aliasing_one_node",
        1,
        r#"
use std::collections::HashMap;
fn scenario(log : Shared<Log>) : void {
    let n : Shared<Node> = share new Node(1, log);
    let m : HashMap<i32, Shared<Node>> = new HashMap<i32, Shared<Node>>();
    for (i of 0..6) { m.put(i, n); }
}
"#,
    );
}

#[test]
fn test_sh_hashmap_many_entries() {
    assert_drop_count(
        "sh_hashmap_many_entries",
        30,
        r#"
use std::collections::HashMap;
fn scenario(log : Shared<Log>) : void {
    let m : HashMap<i32, Shared<Node>> = new HashMap<i32, Shared<Node>>();
    for (i of 0..30) { m.put(i, share new Node(i, log)); }
}
"#,
    );
}

#[test]
fn test_sh_struct_field_handle() {
    assert_drop_count(
        "sh_struct_field_handle",
        1,
        r#"
struct Ref { node : Shared<Node>; tag : i32; }
fn scenario(log : Shared<Log>) : void {
    let n : Shared<Node> = share new Node(1, log);
    let r : Ref = Ref { node: n, tag: 3 };
}
"#,
    );
}

#[test]
fn test_sh_two_structs_on_one_handle() {
    assert_drop_count(
        "sh_two_structs_on_one_handle",
        1,
        r#"
struct Ref { node : Shared<Node>; }
fn scenario(log : Shared<Log>) : void {
    let n : Shared<Node> = share new Node(1, log);
    let a : Ref = Ref { node: n };
    let b : Ref = Ref { node: n };
}
"#,
    );
}

#[test]
fn test_sh_weak_alone_after_the_strong_dies() {
    assert_drop_count(
        "sh_weak_alone_after_the_strong_dies",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    var w : Weak<Node> | null = null;
    { let s : Shared<Node> = share new Node(1, log); w = downgrade s; }
}
"#,
    );
}

#[test]
fn test_sh_weak_upgrade_while_alive() {
    assert_drop_count(
        "sh_weak_upgrade_while_alive",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    let s : Shared<Node> = share new Node(1, log);
    let w = downgrade s;
    let up = upgrade w;
    if (up == null) { let extra : Node = new Node(0, log); }
}
"#,
    );
}

#[test]
fn test_sh_weak_upgrade_after_death_is_null() {
    assert_drop_count(
        "sh_weak_upgrade_after_death_is_null",
        1,
        r#"
fn weakOf(log : Shared<Log>) : Weak<Node> {
    let s : Shared<Node> = share new Node(1, log);
    return downgrade s;
}
fn scenario(log : Shared<Log>) : void {
    let w = weakOf(log);
    let up = upgrade w;
    if (up != null) { let extra : Node = new Node(0, log); }
}
"#,
    );
}

#[test]
fn test_sh_many_weaks_one_strong() {
    assert_drop_count(
        "sh_many_weaks_one_strong",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    let s : Shared<Node> = share new Node(1, log);
    let a = downgrade s; let b = downgrade s; let c = a; let d = b;
}
"#,
    );
}

#[test]
fn test_sh_weak_field_does_not_keep_alive() {
    assert_drop_count(
        "sh_weak_field_does_not_keep_alive",
        21,
        r#"
class Watcher { pub peer : Weak<Tag> | null = null; constructor() {} }
fn scenario(log : Shared<Log>) : void {
    var w : Watcher = new Watcher();
    { let s : Shared<Tag> = share new Tag(2, log); w.peer = downgrade s; }
    let t : Tag = new Tag(1, log);
}
"#,
    );
}

#[test]
fn test_sh_unshare_the_sole_handle() {
    assert_drop_count(
        "sh_unshare_the_sole_handle",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    let s : Shared<Node> = share new Node(1, log);
    let back = unshare s;
}
"#,
    );
}

#[test]
fn test_sh_unshare_contended_gives_null() {
    assert_drop_count(
        "sh_unshare_contended_gives_null",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    let s : Shared<Node> = share new Node(1, log);
    let keep = s;
    let back = unshare s;
    if (back != null) { let extra : Node = new Node(0, log); }
}
"#,
    );
}

#[test]
fn test_sh_ternary_picks_one_handle() {
    assert_drop_count(
        "sh_ternary_picks_one_handle",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    let a : Shared<Node> = share new Node(1, log);
    let b : Shared<Node> = share new Node(2, log);
    let c = log.n == 0 ? a : b;
}
"#,
    );
}

#[test]
fn test_sh_handle_across_an_exception() {
    assert_drop_count(
        "sh_handle_across_an_exception",
        1,
        r#"
exception Boom extends RuntimeException { constructor(m : string) { super(m); } }
fn risky(s : Shared<Node>) : i32 ! Boom { let t = s; if (t.v == 1) { throw Boom("x"); } return 0; }
fn scenario(log : Shared<Log>) : void {
    let a : Shared<Node> = share new Node(1, log);
    try { let r = risky(a); } catch e : Boom { }
}
"#,
    );
}

#[test]
fn test_sh_handle_built_inside_a_failing_call() {
    assert_drop_count(
        "sh_handle_built_inside_a_failing_call",
        1,
        r#"
exception Boom extends RuntimeException { constructor(m : string) { super(m); } }
fn risky(log : Shared<Log>) : i32 ! Boom {
    let s : Shared<Node> = share new Node(1, log);
    let t = s;
    throw Boom("x");
}
fn scenario(log : Shared<Log>) : void { try { let r = risky(log); } catch e : Boom { } }
"#,
    );
}

#[test]
fn test_sh_early_return_with_aliases() {
    assert_drop_count(
        "sh_early_return_with_aliases",
        1,
        r#"
fn early(log : Shared<Log>) : i32 {
    let a : Shared<Node> = share new Node(1, log);
    let b = a;
    if (b.v == 1) { return 1; }
    let c = b;
    return 0;
}
fn scenario(log : Shared<Log>) : void { let r = early(log); }
"#,
    );
}

#[test]
fn test_sh_break_with_a_live_alias() {
    assert_drop_count(
        "sh_break_with_a_live_alias",
        3,
        r#"
fn scenario(log : Shared<Log>) : void {
    var i : i32 = 0;
    while (true) {
        let a : Shared<Node> = share new Node(i, log);
        let b = a;
        if (i == 2) { break; }
        i = i + 1;
    }
}
"#,
    );
}

#[test]
fn test_sh_spawned_task_reads_a_handle() {
    assert_drop_count(
        "sh_spawned_task_reads_a_handle",
        1,
        r#"
fn readIt(s : Shared<Node>) : i32 { return s.v; }
fn scenario(log : Shared<Log>) : void {
    let a : Shared<Node> = share new Node(5, log);
    let t = spawn readIt(a);
    let v = await t;
}
"#,
    );
}

#[test]
fn test_sh_handle_outlives_the_launching_scope() {
    assert_drop_count(
        "sh_handle_outlives_the_launching_scope",
        1,
        r#"
fn readIt(s : Shared<Node>) : i32 { return s.v; }
fn launch(log : Shared<Log>) : Future<i32> {
    let a : Shared<Node> = share new Node(5, log);
    return spawn readIt(a);
}
fn scenario(log : Shared<Log>) : void { let t = launch(log); let v = await t; }
"#,
    );
}

#[test]
fn test_sh_handles_released_in_reverse_order() {
    assert_drop_count(
        "sh_handles_released_in_reverse_order",
        321,
        r#"
fn scenario(log : Shared<Log>) : void {
    let a : Shared<Tag> = share new Tag(1, log);
    let b : Shared<Tag> = share new Tag(2, log);
    let c : Shared<Tag> = share new Tag(3, log);
}
"#,
    );
}

#[test]
fn test_sh_alias_extends_the_lifetime_past_the_first_handle() {
    assert_drop_count(
        "sh_alias_extends_the_lifetime_past_the_first_handle",
        12,
        r#"
fn scenario(log : Shared<Log>) : void {
    let keep : Shared<Tag> = share new Tag(2, log);
    { let first : Shared<Tag> = share new Tag(1, log); }
    let alias = keep;
}
"#,
    );
}

#[test]
fn test_sh_handle_to_a_class_with_an_owned_buffer() {
    assert_drop_count(
        "sh_handle_to_a_class_with_an_owned_buffer",
        1,
        r#"
class Big {
    data : i64[]; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.data = new i64[256]; self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void {
    let a : Shared<Big> = share new Big(log);
    let b = a; let c = b;
}
"#,
    );
}

#[test]
fn test_sh_handle_to_a_subclass() {
    assert_drop_count(
        "sh_handle_to_a_subclass",
        2,
        r#"
class Base {
    pub log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
class Sub extends Base {
    constructor(log : Shared<Log>) { super(log); }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void { let s : Shared<Sub> = share new Sub(log); let t = s; }
"#,
    );
}

#[test]
fn test_sh_handle_chain_of_holders() {
    assert_drop_count(
        "sh_handle_chain_of_holders",
        4,
        r#"
class Link {
    pub next : Shared<Link> | null = null;
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void {
    var a : Shared<Link> = share new Link(log);
    var b : Shared<Link> = share new Link(log);
    var c : Shared<Link> = share new Link(log);
    let d : Shared<Link> = share new Link(log);
    a.next = b; b.next = c; c.next = d;
}
"#,
    );
}

#[test]
fn test_sh_shared_buffer_two_owners() {
    assert_drop_count(
        "sh_shared_buffer_two_owners",
        0,
        r#"
class Viewer { buf : Shared<i32[]>; constructor(own b : Shared<i32[]>) { self.buf = b; } }
fn scenario(log : Shared<Log>) : void {
    let s : Shared<i32[]> = share new i32[8];
    let a : Viewer = new Viewer(s);
    let b : Viewer = new Viewer(s);
}
"#,
    );
}

#[test]
fn test_sh_nested_ternary_of_handles() {
    assert_drop_count(
        "sh_nested_ternary_of_handles",
        3,
        r#"
fn scenario(log : Shared<Log>) : void {
    let a : Shared<Node> = share new Node(1, log);
    let b : Shared<Node> = share new Node(2, log);
    let c : Shared<Node> = share new Node(3, log);
    let k : i32 = log.n;
    let pick = k == 0 ? (k == 1 ? a : b) : c;
}
"#,
    );
}

#[test]
fn test_sh_match_picks_a_handle() {
    assert_drop_count(
        "sh_match_picks_a_handle",
        4,
        r#"
enum Side { Left, Right }
fn pick(s : Side, log : Shared<Log>) : Shared<Node> {
    let a : Shared<Node> = share new Node(1, log);
    let b : Shared<Node> = share new Node(2, log);
    return match s { Side::Left => a, Side::Right => b };
}
fn scenario(log : Shared<Log>) : void {
    let x = pick(Side::Right, log);
    let y = pick(Side::Left, log);
}
"#,
    );
}

#[test]
fn test_sh_ternary_returned() {
    assert_drop_count(
        "sh_ternary_returned",
        4,
        r#"
fn either(flag : bool, log : Shared<Log>) : Shared<Node> {
    let a : Shared<Node> = share new Node(1, log);
    let b : Shared<Node> = share new Node(2, log);
    return flag ? a : b;
}
fn scenario(log : Shared<Log>) : void {
    let x = either(true, log);
    let y = either(false, log);
}
"#,
    );
}

#[test]
fn test_sh_ternary_stored_into_a_field() {
    assert_drop_count(
        "sh_ternary_stored_into_a_field",
        2,
        r#"
class Slot { pub cur : Shared<Node>; constructor(n : Shared<Node>) { self.cur = n; } }
fn scenario(log : Shared<Log>) : void {
    let a : Shared<Node> = share new Node(1, log);
    let b : Shared<Node> = share new Node(2, log);
    var s : Slot = new Slot(a);
    s.cur = log.n == 0 ? b : a;
}
"#,
    );
}

#[test]
fn test_sh_ternary_mixing_a_fresh_arm_and_an_alias() {
    assert_drop_count(
        "sh_ternary_mixing_a_fresh_arm_and_an_alias",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    let a : Shared<Node> = share new Node(1, log);
    let fresh = log.n == 0 ? share new Node(2, log) : a;
    let alias = log.n == 0 ? a : share new Node(3, log);
}
"#,
    );
}

#[test]
fn test_sh_ternary_reassigned_handle() {
    assert_drop_count(
        "sh_ternary_reassigned_handle",
        3,
        r#"
fn scenario(log : Shared<Log>) : void {
    let a : Shared<Node> = share new Node(1, log);
    let b : Shared<Node> = share new Node(2, log);
    var c : Shared<Node> = share new Node(3, log);
    c = log.n == 0 ? a : b;
}
"#,
    );
}

#[test]
fn test_sh_ternary_tail_of_a_function() {
    assert_drop_count(
        "sh_ternary_tail_of_a_function",
        2,
        r#"
fn pickFirst(log : Shared<Log>) : Shared<Node> {
    let a : Shared<Node> = share new Node(1, log);
    let b : Shared<Node> = share new Node(2, log);
    let flag : bool = a.v < b.v;
    return flag ? a : b;
}
fn scenario(log : Shared<Log>) : void { let c = pickFirst(log); let v = c.v; }
"#,
    );
}

#[test]
fn test_sh_discarded_result_in_a_loop() {
    assert_drop_count(
        "sh_discarded_result_in_a_loop",
        9,
        r#"
fn make(v : i32, log : Shared<Log>) : Shared<Node> { return share new Node(v, log); }
fn scenario(log : Shared<Log>) : void { for (i of 0..9) { make(i, log); } }
"#,
    );
}

#[test]
fn test_sh_discarded_alias_result_keeps_the_object() {
    assert_drop_count(
        "sh_discarded_alias_result_keeps_the_object",
        1,
        r#"
fn same(s : Shared<Node>) : Shared<Node> { return s; }
fn scenario(log : Shared<Log>) : void {
    let a : Shared<Node> = share new Node(1, log);
    same(a); same(a); same(a);
}
"#,
    );
}

#[test]
fn test_sh_nullable_handle_field_released_with_its_owner() {
    assert_drop_count(
        "sh_nullable_handle_field_released_with_its_owner",
        1,
        r#"
class Holder { pub cur : Shared<Node> | null = null; constructor() {} }
fn scenario(log : Shared<Log>) : void {
    var h : Holder = new Holder();
    h.cur = share new Node(1, log);
}
"#,
    );
}

#[test]
fn test_sh_nullable_handle_field_cleared() {
    assert_drop_count(
        "sh_nullable_handle_field_cleared",
        1,
        r#"
class Holder { pub cur : Shared<Node> | null = null; constructor() {} }
fn scenario(log : Shared<Log>) : void {
    var h : Holder = new Holder();
    h.cur = share new Node(1, log);
    h.cur = null;
}
"#,
    );
}

#[test]
fn test_sh_nullable_handle_field_replaced() {
    assert_drop_count(
        "sh_nullable_handle_field_replaced",
        2,
        r#"
class Holder { pub cur : Shared<Node> | null = null; constructor() {} }
fn scenario(log : Shared<Log>) : void {
    var h : Holder = new Holder();
    h.cur = share new Node(1, log);
    h.cur = share new Node(2, log);
}
"#,
    );
}

#[test]
fn test_sh_nullable_weak_field_released_with_its_owner() {
    assert_drop_count(
        "sh_nullable_weak_field_released_with_its_owner",
        1,
        r#"
class Watcher { pub peer : Weak<Node> | null = null; constructor() {} }
fn scenario(log : Shared<Log>) : void {
    let s : Shared<Node> = share new Node(1, log);
    var w : Watcher = new Watcher();
    w.peer = downgrade s;
}
"#,
    );
}

#[test]
fn test_sh_bare_handle_kept_by_a_returned_object() {
    assert_drop_count(
        "sh_bare_handle_kept_by_a_returned_object",
        12,
        r#"
class Holder { node : Shared<Tag>; constructor(n : Shared<Tag>) { self.node = n; } }
fn build(log : Shared<Log>) : Holder {
    let n : Shared<Tag> = share new Tag(2, log);
    return new Holder(n);
}
fn scenario(log : Shared<Log>) : void {
    let h : Holder = build(log);
    let t : Tag = new Tag(1, log);
}
"#,
    );
}

#[test]
fn test_sh_bare_handle_kept_by_two_returned_objects() {
    assert_drop_count(
        "sh_bare_handle_kept_by_two_returned_objects",
        1,
        r#"
class Holder { node : Shared<Node>; constructor(n : Shared<Node>) { self.node = n; } }
class Pair { a : Holder; b : Holder; constructor(own a : Holder, own b : Holder) { self.a = a; self.b = b; } }
fn build(log : Shared<Log>) : Pair {
    let n : Shared<Node> = share new Node(1, log);
    return new Pair(new Holder(n), new Holder(n));
}
fn scenario(log : Shared<Log>) : void { let p : Pair = build(log); }
"#,
    );
}

#[test]
fn test_sh_void_method_tail_store_releases_the_old_handle() {
    assert_drop_count(
        "sh_void_method_tail_store_releases_the_old_handle",
        3,
        r#"
class Slot {
    cur : Shared<Node>; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.cur = share new Node(0, log); self.log = log; }
    pub fn bump(mut self) : void { let v : i32 = self.cur.v + 1; self.cur = share new Node(v, self.log); }
}
fn scenario(log : Shared<Log>) : void { var s : Slot = new Slot(log); s.bump(); s.bump(); }
"#,
    );
}

#[test]
fn test_sh_void_function_tail_reassign() {
    assert_drop_count(
        "sh_void_function_tail_reassign",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    var a : Shared<Node> = share new Node(1, log);
    a = share new Node(2, log);
}
"#,
    );
}

#[test]
fn test_sh_void_function_tail_store_through_a_handle() {
    assert_drop_count(
        "sh_void_function_tail_store_through_a_handle",
        2,
        r#"
class Box2 { pub item : Shared<Node> | null = null; constructor() {} }
fn scenario(log : Shared<Log>) : void {
    var b : Shared<Box2> = share new Box2();
    let n : Shared<Node> = share new Node(1, log);
    b.item = n;
    b.item = share new Node(2, log);
}
"#,
    );
}

#[test]
fn test_sh_doubly_linked_with_weak_back_edges() {
    assert_drop_count(
        "sh_doubly_linked_with_weak_back_edges",
        3,
        r#"
class Link {
    pub next : Shared<Link> | null = null;
    pub prev : Weak<Link> | null = null;
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void {
    var a : Shared<Link> = share new Link(log);
    var b : Shared<Link> = share new Link(log);
    var c : Shared<Link> = share new Link(log);
    a.next = b; b.prev = downgrade a;
    b.next = c; c.prev = downgrade b;
}
"#,
    );
}

#[test]
fn test_sh_tree_of_shared_children() {
    assert_drop_count(
        "sh_tree_of_shared_children",
        7,
        r#"
class Tree {
    pub left : Shared<Tree> | null = null;
    pub right : Shared<Tree> | null = null;
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn grow(depth : i32, log : Shared<Log>) : Shared<Tree> {
    var t : Shared<Tree> = share new Tree(log);
    if (depth > 1) { t.left = grow(depth - 1, log); t.right = grow(depth - 1, log); }
    return t;
}
fn scenario(log : Shared<Log>) : void { let root = grow(3, log); }
"#,
    );
}

#[test]
fn test_sh_subtree_outlives_its_root() {
    assert_drop_count(
        "sh_subtree_outlives_its_root",
        7,
        r#"
class Tree {
    pub left : Shared<Tree> | null = null;
    pub right : Shared<Tree> | null = null;
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn grow(depth : i32, log : Shared<Log>) : Shared<Tree> {
    var t : Shared<Tree> = share new Tree(log);
    if (depth > 1) { t.left = grow(depth - 1, log); t.right = grow(depth - 1, log); }
    return t;
}
fn keepLeft(log : Shared<Log>) : Shared<Tree> | null {
    let root = grow(3, log);
    return root.left;
}
fn scenario(log : Shared<Log>) : void { let sub = keepLeft(log); }
"#,
    );
}

#[test]
fn test_sh_match_arm_block_ending_in_an_alias() {
    assert_drop_count(
        "sh_match_arm_block_ending_in_an_alias",
        2,
        r#"
enum Side { Left, Right }
fn scenario(log : Shared<Log>) : void {
    let a : Shared<Node> = share new Node(1, log);
    let b : Shared<Node> = share new Node(2, log);
    let s : Side = log.n == 0 ? Side::Left : Side::Right;
    let c = match s {
        Side::Left => { let k : i32 = a.v; a; },
        Side::Right => b,
    };
}
"#,
    );
}

#[test]
fn test_sh_match_arm_block_returned() {
    assert_drop_count(
        "sh_match_arm_block_returned",
        4,
        r#"
enum Side { Left, Right }
fn pick(s : Side, log : Shared<Log>) : Shared<Node> {
    let a : Shared<Node> = share new Node(1, log);
    let b : Shared<Node> = share new Node(2, log);
    return match s {
        Side::Left => { let k : i32 = a.v; a; },
        Side::Right => { let k : i32 = b.v; b; },
    };
}
fn scenario(log : Shared<Log>) : void { let x = pick(Side::Left, log); let y = pick(Side::Right, log); }
"#,
    );
}

/// A struct built by a call that is also given a `Shared` log: the release of
/// the result runs on the struct and never on the log, whose block is no
/// `Pair`. The object `build` names is not released by its caller, so the
/// program is held to its values and to releasing nothing twice.
#[test]
fn test_drop_struct_built_beside_a_shared_handle_never_frees_the_handle() {
    const PROGRAM: &str = r#"
class Log { pub base : i32; constructor(base : i32) { self.base = base; } }
class Node { pub v : i32; constructor(v : i32) { self.v = v; } }
struct Pair { pub left : Node; pub right : Node; }

fn build(k : i32, log : Shared<Log>) : Pair {
    let left = new Node(k + log.base);
    return Pair { left: left, right: new Node(k) };
}

fn main() : i32 {
    let log : Shared<Log> = share new Log(1);
    for (i of 0..9) {
        let pair = build(i, log);
        if (pair.left.v != i + 1) { return 1; }
        if (pair.right.v != i) { return 2; }
    }
    return log.base - 1;
}
"#;
    let tag = "struct_built_beside_a_shared_handle";
    let (allocs, frees) = tally_at(PROGRAM, tag, OptLevel::O0);
    assert!(
        frees <= allocs,
        "{tag}: {allocs} allocations against {frees} releases"
    );
}
