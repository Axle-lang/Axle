//! Hand-written `drop()` bodies and the releases the compiler appends to them.
//!
//! A user destructor runs first; the owned fields it leaves alone are then
//! released exactly as a synthesised destructor releases them, and the base
//! destructor runs last. A field the body releases, aliases or hands away is
//! left to the body. Each program counts its `drop()` calls through a shared
//! log and is held to as many releases as allocations.

use super::drop_support::assert_drop_count;

#[test]
fn test_explicit_drop_is_not_repeated_at_scope_exit() {
    assert_drop_count(
        "explicit_drop_is_not_repeated_at_scope_exit",
        1,
        r#"
fn scenario(log : Shared<Log>) : void { let a : Node = new Node(1, log); drop a; }
"#,
    );
}

#[test]
fn test_owner_without_drop_releases_its_node() {
    assert_drop_count(
        "owner_without_drop_releases_its_node",
        1,
        r#"
class Owner { inner : Node; constructor(log : Shared<Log>) { self.inner = new Node(1, log); } }
fn scenario(log : Shared<Log>) : void { let o : Owner = new Owner(log); }
"#,
    );
}

#[test]
fn test_owner_with_drop_releases_its_node_after_its_body() {
    assert_drop_count(
        "owner_with_drop_releases_its_node_after_its_body",
        2,
        r#"
class Owner {
    inner : Node; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.inner = new Node(1, log); self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void { let o : Owner = new Owner(log); }
"#,
    );
}

#[test]
fn test_owner_drop_reads_its_node_before_the_release() {
    assert_drop_count(
        "owner_drop_reads_its_node_before_the_release",
        2,
        r#"
class Owner {
    inner : Node; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.inner = new Node(7, log); self.log = log; }
    drop() { if (self.inner.v == 7) { self.log.n = self.log.n + 1; } }
}
fn scenario(log : Shared<Log>) : void { let o : Owner = new Owner(log); }
"#,
    );
}

#[test]
fn test_owner_drop_releasing_its_node_by_hand() {
    assert_drop_count(
        "owner_drop_releasing_its_node_by_hand",
        2,
        r#"
class Owner {
    inner : Node; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.inner = new Node(1, log); self.log = log; }
    drop() { drop self.inner; self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void { let o : Owner = new Owner(log); }
"#,
    );
}

#[test]
fn test_owner_drop_with_a_buffer_and_a_node() {
    assert_drop_count(
        "owner_drop_with_a_buffer_and_a_node",
        2,
        r#"
class Owner {
    inner : Node; data : i64[]; log : Shared<Log>;
    constructor(log : Shared<Log>) {
        self.inner = new Node(1, log); self.data = new i64[64]; self.log = log;
    }
    drop() { self.data[0] = 1; self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void { let o : Owner = new Owner(log); }
"#,
    );
}

#[test]
fn test_owner_drop_releasing_its_buffer_by_hand() {
    assert_drop_count(
        "owner_drop_releasing_its_buffer_by_hand",
        1,
        r#"
class Owner {
    data : i64[]; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.data = new i64[64]; self.log = log; }
    drop() { drop self.data; self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void { let o : Owner = new Owner(log); }
"#,
    );
}

#[test]
fn test_three_nested_owners_each_with_drop() {
    assert_drop_count(
        "three_nested_owners_each_with_drop",
        4,
        r#"
class Mid {
    inner : Node; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.inner = new Node(1, log); self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
class Top {
    mid : Mid; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.mid = new Mid(log); self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
class Root {
    top : Top; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.top = new Top(log); self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void { let r : Root = new Root(log); }
"#,
    );
}

#[test]
fn test_subclass_and_base_both_with_drop() {
    assert_drop_count(
        "subclass_and_base_both_with_drop",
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
fn scenario(log : Shared<Log>) : void { let s : Sub = new Sub(log); }
"#,
    );
}

#[test]
fn test_subclass_without_drop_runs_the_base_drop() {
    assert_drop_count(
        "subclass_without_drop_runs_the_base_drop",
        1,
        r#"
class Base {
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
class Sub extends Base {
    pub extra : i64[];
    constructor(log : Shared<Log>) { super(log); self.extra = new i64[8]; }
}
fn scenario(log : Shared<Log>) : void { let s : Sub = new Sub(log); }
"#,
    );
}

#[test]
fn test_subclass_with_drop_over_a_base_owning_a_node() {
    assert_drop_count(
        "subclass_with_drop_over_a_base_owning_a_node",
        2,
        r#"
class Base {
    inner : Node;
    constructor(log : Shared<Log>) { self.inner = new Node(1, log); }
}
class Sub extends Base {
    log : Shared<Log>;
    constructor(log : Shared<Log>) { super(log); self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void { let s : Sub = new Sub(log); }
"#,
    );
}

#[test]
fn test_both_levels_own_a_node_and_declare_drop() {
    assert_drop_count(
        "both_levels_own_a_node_and_declare_drop",
        4,
        r#"
class Base {
    a : Node; pub log : Shared<Log>;
    constructor(log : Shared<Log>) { self.a = new Node(1, log); self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
class Sub extends Base {
    b : Node;
    constructor(log : Shared<Log>) { super(log); self.b = new Node(2, log); }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void { let s : Sub = new Sub(log); }
"#,
    );
}

#[test]
fn test_shared_kept_by_two_owners_drops_once() {
    assert_drop_count(
        "shared_kept_by_two_owners_drops_once",
        1,
        r#"
class Holder {
    node : Shared<Node>;
    constructor(n : Shared<Node>) { self.node = n; }
}
fn scenario(log : Shared<Log>) : void {
    let n : Shared<Node> = share new Node(1, log);
    let h1 : Holder = new Holder(n);
    let h2 : Holder = new Holder(n);
}
"#,
    );
}

#[test]
fn test_owner_with_drop_holding_an_array_of_objects() {
    assert_drop_count(
        "owner_with_drop_holding_an_array_of_objects",
        5,
        r#"
class Bag {
    items : Node[]; log : Shared<Log>;
    constructor(log : Shared<Log>) {
        self.log = log;
        self.items = new Node[4];
        for (i of 0..4) { self.items[i as i64] = new Node(i, log); }
    }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void { let b : Bag = new Bag(log); }
"#,
    );
}

#[test]
fn test_owner_with_drop_replacing_a_field() {
    assert_drop_count(
        "owner_with_drop_replacing_a_field",
        4,
        r#"
class Slot {
    cur : Node; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.cur = new Node(0, log); self.log = log; }
    pub fn replace(mut self, v : i32) : void { self.cur = new Node(v, self.log); }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void {
    var s : Slot = new Slot(log);
    s.replace(1); s.replace(2);
}
"#,
    );
}

#[test]
fn test_drop_calling_a_method_on_self() {
    assert_drop_count(
        "drop_calling_a_method_on_self",
        2,
        r#"
class Counted {
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    fn bump(mut self) : void { self.log.n = self.log.n + 1; }
    drop() { self.bump(); self.bump(); }
}
fn scenario(log : Shared<Log>) : void { let c : Counted = new Counted(log); }
"#,
    );
}

#[test]
fn test_drop_allocating_a_temporary() {
    assert_drop_count(
        "drop_allocating_a_temporary",
        1,
        r#"
class Scratch {
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    drop() {
        var tmp : i64[] = new i64[32];
        tmp[0] = 1;
        self.log.n = self.log.n + tmp[0] as i32;
    }
}
fn scenario(log : Shared<Log>) : void { let s : Scratch = new Scratch(log); }
"#,
    );
}

#[test]
fn test_drop_building_a_node_of_its_own() {
    assert_drop_count(
        "drop_building_a_node_of_its_own",
        2,
        r#"
class Spawner {
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    drop() { let n : Node = new Node(9, self.log); self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void { let s : Spawner = new Spawner(log); }
"#,
    );
}

#[test]
fn test_drop_with_a_string_field() {
    assert_drop_count(
        "drop_with_a_string_field",
        1,
        r#"
class Named {
    name : string; log : Shared<Log>;
    constructor(n : i32, log : Shared<Log>) { self.name = n.toString(); self.log = log; }
    drop() { if (self.name.length > 0) { self.log.n = self.log.n + 1; } }
}
fn scenario(log : Shared<Log>) : void { let x : Named = new Named(42, log); }
"#,
    );
}

#[test]
fn test_drop_reading_a_shared_field_through() {
    assert_drop_count(
        "drop_reading_a_shared_field_through",
        2,
        r#"
class Reader {
    peer : Shared<Node>; log : Shared<Log>;
    constructor(p : Shared<Node>, log : Shared<Log>) { self.peer = p; self.log = log; }
    drop() { if (self.peer.v == 4) { self.log.n = self.log.n + 1; } }
}
fn scenario(log : Shared<Log>) : void {
    let p : Shared<Node> = share new Node(4, log);
    let r : Reader = new Reader(p, log);
}
"#,
    );
}

#[test]
fn test_drop_passing_its_field_to_a_borrowing_function() {
    assert_drop_count(
        "drop_passing_its_field_to_a_borrowing_function",
        2,
        r#"
fn peek(n : Node) : i32 { return n.v; }
class Owner {
    inner : Node; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.inner = new Node(6, log); self.log = log; }
    drop() { if (peek(self.inner) == 6) { self.log.n = self.log.n + 1; } }
}
fn scenario(log : Shared<Log>) : void { let o : Owner = new Owner(log); }
"#,
    );
}

#[test]
fn test_drop_whose_last_statement_reads_the_field() {
    assert_drop_count(
        "drop_whose_last_statement_reads_the_field",
        2,
        r#"
class Owner {
    inner : Node; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.inner = new Node(1, log); self.log = log; }
    drop() { self.log.n = self.log.n + self.inner.v; }
}
fn scenario(log : Shared<Log>) : void { let o : Owner = new Owner(log); }
"#,
    );
}

#[test]
fn test_drop_with_an_early_return_still_counts_once() {
    assert_drop_count(
        "drop_with_an_early_return_still_counts_once",
        1,
        r#"
class Quick {
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    drop() {
        self.log.n = self.log.n + 1;
        if (self.log.n > 0) { return; }
        self.log.n = self.log.n + 100;
    }
}
fn scenario(log : Shared<Log>) : void { let q : Quick = new Quick(log); }
"#,
    );
}

#[test]
fn test_many_owners_with_drop_in_a_loop() {
    assert_drop_count(
        "many_owners_with_drop_in_a_loop",
        20,
        r#"
class Owner {
    inner : Node; log : Shared<Log>;
    constructor(v : i32, log : Shared<Log>) { self.inner = new Node(v, log); self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void {
    for (i of 0..10) { let o : Owner = new Owner(i, log); }
}
"#,
    );
}

#[test]
fn test_owner_returned_from_a_factory_keeps_its_node_until_the_caller() {
    assert_drop_count(
        "owner_returned_from_a_factory_keeps_its_node_until_the_caller",
        2,
        r#"
class Owner {
    pub inner : Node; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.inner = new Node(1, log); self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn make(log : Shared<Log>) : Owner { return new Owner(log); }
fn scenario(log : Shared<Log>) : void { let o : Owner = make(log); let v = o.inner.v; }
"#,
    );
}

#[test]
fn test_linked_chain_of_owned_nodes() {
    assert_drop_count(
        "linked_chain_of_owned_nodes",
        30,
        r#"
class Link {
    pub next : Link | null = null;
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn chain(depth : i32, log : Shared<Log>) : Link {
    var head : Link = new Link(log);
    if (depth > 1) { head.next = chain(depth - 1, log); }
    return head;
}
fn scenario(log : Shared<Log>) : void { let c : Link = chain(30, log); }
"#,
    );
}

#[test]
fn test_own_parameter_stored_into_a_returned_owner() {
    assert_drop_count(
        "own_parameter_stored_into_a_returned_owner",
        2,
        r#"
class Owner {
    inner : Node; log : Shared<Log>;
    constructor(own n : Node, log : Shared<Log>) { self.inner = n; self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn wrap(own n : Node, log : Shared<Log>) : Owner { return new Owner(own n, log); }
fn scenario(log : Shared<Log>) : void { let o : Owner = wrap(new Node(1, log), log); }
"#,
    );
}

#[test]
fn test_drop_with_a_try_catch_inside() {
    assert_drop_count(
        "drop_with_a_try_catch_inside",
        1,
        r#"
exception Boom extends RuntimeException { constructor(m : string) { super(m); } }
fn fail() : void ! Boom { throw Boom("x"); }
class Careful {
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    drop() { try { fail(); } catch e : Boom { self.log.n = self.log.n + 1; } }
}
fn scenario(log : Shared<Log>) : void { let c : Careful = new Careful(log); }
"#,
    );
}

#[test]
fn test_drop_concatenating_strings() {
    assert_drop_count(
        "drop_concatenating_strings",
        1,
        r#"
class Talker {
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    drop() {
        let s : string = "a" + 1.toString() + "b";
        if (s.length == 3) { self.log.n = self.log.n + 1; }
    }
}
fn scenario(log : Shared<Log>) : void { let t : Talker = new Talker(log); }
"#,
    );
}

#[test]
fn test_explicit_drop_in_every_iteration() {
    assert_drop_count(
        "explicit_drop_in_every_iteration",
        8,
        r#"
fn scenario(log : Shared<Log>) : void {
    for (i of 0..8) { let a : Node = new Node(i, log); drop a; }
}
"#,
    );
}

#[test]
fn test_owner_kept_alive_by_a_shared_handle_across_a_call() {
    assert_drop_count(
        "owner_kept_alive_by_a_shared_handle_across_a_call",
        2,
        r#"
class Owner {
    inner : Node; log : Shared<Log>;
    constructor(log : Shared<Log>) { self.inner = new Node(1, log); self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn keep(o : Shared<Owner>) : Shared<Owner> { return o; }
fn scenario(log : Shared<Log>) : void {
    let o : Shared<Owner> = share new Owner(log);
    let again = keep(o);
}
"#,
    );
}

#[test]
fn test_nested_shared_owners_each_drop_once() {
    assert_drop_count(
        "nested_shared_owners_each_drop_once",
        3,
        r#"
class Holder {
    node : Shared<Node>; log : Shared<Log>;
    constructor(n : Shared<Node>, log : Shared<Log>) { self.node = n; self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn scenario(log : Shared<Log>) : void {
    let n : Shared<Node> = share new Node(1, log);
    let h1 : Shared<Holder> = share new Holder(n, log);
    let h2 : Holder = new Holder(n, log);
}
"#,
    );
}
