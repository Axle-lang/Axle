//! Two releases that depend on where a value can still be named: a call result
//! that may be one of the call's arguments, and a `drop` written in a `defer`
//! or a `finally`.
//!
//! Each program counts its `drop()` calls through a shared log and exits with
//! the difference from the count it expects. A shape the compiler proves is
//! also held to as many releases as allocations; a shape it cannot prove is
//! withheld, and held only to no destructor running twice.

use super::drop_support::{assert_drop_count, assert_drop_count_withheld};

/// A class whose methods hand their receiver back: `me` through a loop, so no
/// inliner folds the call into a plain copy, and `pick` returning the receiver
/// or its argument, which no verdict can tell apart.
const LINK: &str = r#"
class Link {
    pub v : i32;
    log : Shared<Log>;
    constructor(v : i32, log : Shared<Log>) { self.v = v; self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
    pub fn me(self) : Link {
        let mut k : i32 = 0;
        while (k < self.v) { k = k + 1; }
        return self;
    }
    pub fn pick(self, other : Link, first : bool) : Link {
        let mut k : i32 = 0;
        while (k < self.v) { k = k + 1; }
        if (first) { return self.me(); }
        return other.me();
    }
}
fn eat(own l : Link) : void {}
"#;

fn with_link(scenario: &str) -> String {
    format!("{LINK}{scenario}")
}

#[test]
fn test_call_result_naming_the_receiver_moved_releases_once() {
    assert_drop_count(
        "call_result_naming_the_receiver_moved",
        1,
        &with_link(
            r#"
fn scenario(log : Shared<Log>) : void {
    let a : Link = new Link(3, log);
    let b : Link = a.me();
    eat(b);
}
"#,
        ),
    );
}

#[test]
fn test_call_result_naming_the_receiver_moved_on_one_path_releases_once() {
    assert_drop_count(
        "call_result_naming_the_receiver_moved_on_one_path",
        2,
        &with_link(
            r#"
fn once(log : Shared<Log>, take : bool) : void {
    let a : Link = new Link(3, log);
    let b : Link = a.me();
    if (take) { eat(b); }
}
fn scenario(log : Shared<Log>) : void {
    once(log, true);
    once(log, false);
}
"#,
        ),
    );
}

#[test]
fn test_call_result_naming_the_receiver_kept_releases_the_receiver_once() {
    assert_drop_count(
        "call_result_naming_the_receiver_kept",
        1,
        &with_link(
            r#"
fn scenario(log : Shared<Log>) : void {
    let a : Link = new Link(3, log);
    let b : Link = a.me();
    let seen : i32 = b.v;
}
"#,
        ),
    );
}

#[test]
fn test_call_result_naming_one_of_two_arguments_moved_never_releases_twice() {
    assert_drop_count_withheld(
        "call_result_naming_one_of_two_arguments_moved",
        1,
        &with_link(
            r#"
fn scenario(log : Shared<Log>) : void {
    let a : Link = new Link(3, log);
    let c : Link = new Link(4, log);
    let b : Link = a.pick(c, true);
    eat(b);
}
"#,
        ),
    );
}

/// The store has no declaration to join the result to its receiver, so the
/// receiver is withheld with every argument of the call. The value the store
/// displaces reached no escape before it, so the store releases it: two
/// destructors, one per object, the displaced one at the store and `a` in the
/// callee.
#[test]
fn test_call_result_stored_into_a_name_then_moved_never_releases_twice() {
    assert_drop_count_withheld(
        "call_result_stored_into_a_name_then_moved",
        2,
        &with_link(
            r#"
fn scenario(log : Shared<Log>) : void {
    let a : Link = new Link(3, log);
    let mut b : Link = new Link(0, log);
    b = a.me();
    eat(b);
}
"#,
        ),
    );
}

#[test]
fn test_drop_in_a_defer_releases_on_the_exit_before_it() {
    assert_drop_count(
        "drop_in_a_defer_releases_on_the_exit_before_it",
        2,
        r#"
fn once(log : Shared<Log>, early : bool) : i32 {
    let a : Node = new Node(1, log);
    if (early) { return 1; }
    defer { drop a; }
    return a.v;
}
fn scenario(log : Shared<Log>) : void {
    let x : i32 = once(log, true) + once(log, false);
}
"#,
    );
}

#[test]
fn test_drop_in_a_finally_releases_on_the_exit_before_it() {
    assert_drop_count(
        "drop_in_a_finally_releases_on_the_exit_before_it",
        3,
        r#"
fn once(log : Shared<Log>, at : i32) : i32 {
    let mut a : Node = new Node(1, log);
    if (at == 0) { return 1; }
    try {
        if (at == 1) { return 2; }
        a.v = a.v + 1;
    } finally {
        drop a;
    }
    return 0;
}
fn scenario(log : Shared<Log>) : void {
    let x : i32 = once(log, 0) + once(log, 1) + once(log, 2);
}
"#,
    );
}

#[test]
fn test_drop_in_a_finally_releases_once_when_the_try_raises() {
    assert_drop_count(
        "drop_in_a_finally_releases_once_when_the_try_raises",
        2,
        r#"
exception Boom {
    constructor(m : string) { super(m); }
}
fn once(log : Shared<Log>, raise : bool) : i32 ! Boom {
    let mut a : Node = new Node(1, log);
    try {
        if (raise) { throw Boom("x"); }
        a.v = a.v + 1;
    } finally {
        drop a;
    }
    return 0;
}
fn scenario(log : Shared<Log>) : void {
    try {
        let x : i32 = once(log, false);
        let y : i32 = once(log, true);
    } catch e : Boom {
        let z : i32 = 0;
    }
}
"#,
    );
}

#[test]
fn test_drop_in_a_defer_after_a_reassignment_releases_both() {
    assert_drop_count(
        "drop_in_a_defer_after_a_reassignment_releases_both",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut a : Node = new Node(1, log);
    a = new Node(2, log);
    defer { drop a; }
    let x : i32 = a.v;
}
"#,
    );
}
