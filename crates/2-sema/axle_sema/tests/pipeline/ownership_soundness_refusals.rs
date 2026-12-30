//! The programs the ownership checks must refuse, and the near misses they must
//! keep accepting, asserted on the error code itself.
//!
//! A refusal that moves to another code, or vanishes, turns a use of released
//! storage into a program that compiles and reads freed memory; an acceptance
//! that turns into a refusal rejects a valid program. Every refusal below sits
//! beside the acceptance that differs from it by one gesture.

use super::analyze_code;
use crate::error::ErrorCode;

const NODE: &str = "class Node {
    pub v : i64;
    Node(v : i64) { self.v = v; }
}
";

const CELL: &str = "class Cell {
    pub n : i64;
    Cell() { self.n = 1; }
    pub fn same(self) : Cell { return self; }
    pub fn copy(self) : Cell {
        var c : Cell = new Cell();
        c.n = self.n;
        return c;
    }
    pub fn bump(mut self) : void { self.n = self.n + 1; }
}
";

const TAKE: &str = "fn take(own n : Node) : void { }\n";

const READ: &str = "fn read(n : Node) : i64 { return n.v; }\n";

fn codes(source: &str) -> Vec<ErrorCode> {
    match analyze_code(source) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.iter().map(|e| e.code).collect(),
    }
}

fn program(parts: &[&str]) -> String {
    parts.concat()
}

// ---- a release seen through another name ----

#[test]
fn test_drop_of_a_binding_then_read_of_its_let_alias_is_use_after_drop() {
    let found = codes(&program(&[
        NODE,
        "fn f() : i64 {
            var a : Node = new Node(1);
            let b = a;
            drop a;
            return b.v;
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0506), "{found:?}");
}

#[test]
fn test_drop_then_read_of_an_alias_of_an_alias_is_use_after_drop() {
    let found = codes(&program(&[
        NODE,
        "fn f() : i64 {
            var a : Node = new Node(1);
            let b = a;
            let c = b;
            drop a;
            return c.v;
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0506), "{found:?}");
}

#[test]
fn test_drop_through_the_alias_then_read_of_the_origin_is_use_after_drop() {
    let found = codes(&program(&[
        NODE,
        "fn f() : i64 {
            var a : Node = new Node(1);
            var b = a;
            drop b;
            return a.v;
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0506), "{found:?}");
}

#[test]
fn test_drop_then_alias_passed_to_a_callee_is_use_after_drop() {
    let found = codes(&program(&[
        NODE,
        READ,
        "fn f() : i64 {
            var a : Node = new Node(1);
            let b = a;
            drop a;
            return read(b);
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0506), "{found:?}");
}

#[test]
fn test_drop_of_a_buffer_then_read_through_its_alias_is_use_after_drop() {
    let found = codes(
        "fn f() : i32 {
            var a : i32[] = new i32[2];
            let b = a;
            drop a;
            return b[0];
        }",
    );
    assert!(found.contains(&ErrorCode::E0506), "{found:?}");
}

#[test]
fn test_drop_in_a_loop_then_read_of_an_outer_alias_is_use_after_drop() {
    let found = codes(&program(&[
        NODE,
        "fn f() : i64 {
            var a : Node = new Node(1);
            let b = a;
            for (i of 0..1) {
                drop a;
            }
            return b.v;
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0506), "{found:?}");
}

#[test]
fn test_drop_with_no_alias_read_afterwards_is_accepted() {
    let found = codes(&program(&[
        NODE,
        "fn f() : i64 {
            var a : Node = new Node(1);
            let v : i64 = a.v;
            drop a;
            return v;
        }",
    ]));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn test_alias_read_before_the_drop_is_accepted() {
    let found = codes(&program(&[
        NODE,
        "fn f() : i64 {
            var a : Node = new Node(1);
            let b = a;
            let v : i64 = b.v;
            drop a;
            return v;
        }",
    ]));
    assert!(found.is_empty(), "{found:?}");
}

// ---- a call result that names the caller's storage ----

#[test]
fn test_write_through_an_accessor_result_of_a_readonly_param_is_refused() {
    let found = codes(&program(&[
        CELL,
        "fn reset(h : Cell) : void {
            var d = h.same();
            d.n = 0;
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0283), "{found:?}");
}

#[test]
fn test_write_through_a_chained_accessor_result_is_refused() {
    let found = codes(&program(&[
        CELL,
        "fn reset(h : Cell) : void {
            var d = h.same().same();
            d.n = 0;
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0283), "{found:?}");
}

#[test]
fn test_mut_method_on_an_accessor_result_of_a_readonly_param_is_refused() {
    let found = codes(&program(&[
        CELL,
        "fn bumpAll(h : Cell) : void {
            var d = h.same();
            d.bump();
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0283), "{found:?}");
}

#[test]
fn test_write_through_a_fresh_accessor_result_is_accepted() {
    let found = codes(&program(&[
        CELL,
        "fn scratch(h : Cell) : i64 {
            var d = h.copy();
            d.n = 0;
            return h.n;
        }",
    ]));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn test_direct_field_write_through_a_readonly_class_param_is_refused() {
    let found = codes(&program(&[CELL, "fn reset(h : Cell) : void { h.n = 0; }"]));
    assert!(found.contains(&ErrorCode::E0283), "{found:?}");
}

#[test]
fn test_element_write_through_a_readonly_array_param_is_refused() {
    let found = codes("fn set0(a : i32[]) : void { a[0] = 9; }");
    assert!(found.contains(&ErrorCode::E0283), "{found:?}");
}

#[test]
fn test_element_write_through_a_mut_array_param_is_accepted() {
    let found = codes("fn set0(mut a : i32[]) : void { a[0] = 9; }");
    assert!(found.is_empty(), "{found:?}");
}

// ---- consuming and borrowing ----

#[test]
fn test_read_after_an_own_argument_consumed_the_binding_is_refused() {
    let found = codes(&program(&[
        NODE,
        TAKE,
        "fn f() : i64 {
            let a = new Node(1);
            take(own a);
            return a.v;
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0501), "{found:?}");
}

#[test]
fn test_read_before_an_own_argument_consumes_the_binding_is_accepted() {
    let found = codes(&program(&[
        NODE,
        TAKE,
        "fn f() : i64 {
            let a = new Node(1);
            let v : i64 = a.v;
            take(own a);
            return v;
        }",
    ]));
    assert!(found.is_empty(), "{found:?}");
}

/// The classes an argument can be widened into: a child of `Node`, handed to a
/// parameter typed by the parent or by a nullable slot.
const LEAF: &str = "class Leaf extends Node {
    Leaf(v : i64) { super(v); }
}
fn take_maybe(own n : Node | null) : i64 { return n?.v ?? -1; }
fn read_maybe(n : Node | null) : i64 { return n?.v ?? -1; }
";

/// The argument reaches the callee wrapped in a nullable widening cast; the
/// binding under it is still the one handed over.
#[test]
fn test_binding_widened_into_a_nullable_own_param_twice_is_refused() {
    let found = codes(&program(&[
        NODE,
        LEAF,
        "fn f() : i64 {
            let a : Node = new Node(1);
            let x : i64 = take_maybe(own a);
            return x + take_maybe(own a);
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0501), "{found:?}");
}

/// The same hand-over through an upcast and a nullable widening at once.
#[test]
fn test_child_upcast_into_a_nullable_own_param_then_read_is_refused() {
    let found = codes(&program(&[
        NODE,
        LEAF,
        "fn f() : i64 {
            let a : Leaf = new Leaf(1);
            let x : i64 = take_maybe(own a);
            return x + a.v;
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0501), "{found:?}");
}

/// A constructor that keeps a widened argument takes the binding too.
#[test]
fn test_binding_widened_into_two_owning_ctors_is_refused() {
    let found = codes(&program(&[
        NODE,
        LEAF,
        "class Holder {
            pub slot : Node | null;
            Holder(own n : Node | null) { self.slot = n; }
        }
        fn f() : i64 {
            let a : Leaf = new Leaf(1);
            let h : Holder = new Holder(own a);
            let g : Holder = new Holder(own a);
            return (h.slot?.v ?? 0) + (g.slot?.v ?? 0);
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0501), "{found:?}");
}

/// A derived constructor over a base that keeps `kept` and only reads `read`.
fn derived_constructor(body: &str) -> String {
    program(&[
        NODE,
        &format!(
            "class Base {{
                pub kept : Node;
                pub n : i64;
                Base(own kept : Node, read : Node) {{ self.kept = kept; self.n = read.v; }}
            }}
            class Derived extends Base {{
                Derived() {{
                    let a : Node = new Node(1);
                    let b : Node = new Node(2);
                    {body}
                }}
            }}"
        ),
    ])
}

/// `super(own a, …)` takes `a` as `new Base(own a, …)` does: no later use of it stands.
#[test]
fn test_binding_used_after_super_took_it_is_refused() {
    let bodies = [
        "super(own a, b); drop a;",
        "super(own a, b); self.n = a.v;",
        "super(own a, b); self.kept = a;",
    ];
    for body in bodies {
        let found = codes(&derived_constructor(body));
        assert!(found.contains(&ErrorCode::E0501), "{body}: {found:?}");
    }
}

/// Control: what the base only reads stays the derived constructor's.
#[test]
fn test_binding_super_only_read_is_accepted_afterwards() {
    for body in ["super(own a, b); self.n = b.v;", "super(own a, b); drop b;"] {
        let found = codes(&derived_constructor(body));
        assert!(found.is_empty(), "{body}: {found:?}");
    }
}

/// Control: a widened argument lent to a borrowing parameter stays live.
#[test]
fn test_binding_widened_into_a_borrowed_nullable_param_twice_is_accepted() {
    let found = codes(&program(&[
        NODE,
        LEAF,
        "fn f() : i64 {
            let a : Leaf = new Leaf(1);
            return read_maybe(a) + read_maybe(a) + a.v;
        }",
    ]));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn test_borrowed_param_given_to_an_own_param_is_refused() {
    let found = codes(&program(&[
        NODE,
        TAKE,
        "fn pass(n : Node) : void { take(own n); }",
    ]));
    assert!(found.contains(&ErrorCode::E0504), "{found:?}");
}

#[test]
fn test_own_param_given_to_an_own_param_is_accepted() {
    let found = codes(&program(&[
        NODE,
        TAKE,
        "fn pass(own n : Node) : void { take(own n); }",
    ]));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn test_borrowed_param_returned_as_an_object_is_refused() {
    let found = codes(&program(&[NODE, "fn pick(a : Node) : Node { return a; }"]));
    assert!(found.contains(&ErrorCode::E0513), "{found:?}");
}

#[test]
fn test_own_param_returned_as_an_object_is_accepted() {
    let found = codes(&program(&[
        NODE,
        "fn pick(own a : Node) : Node { return a; }",
    ]));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn test_borrowed_param_stored_into_an_owning_field_is_refused() {
    let found = codes(&program(&[
        NODE,
        "class Holder {
            pub n : Node;
            Holder(n : Node) { self.n = n; }
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0513), "{found:?}");
}

#[test]
fn test_borrowed_param_stored_into_an_array_element_is_refused() {
    let found = codes(&program(&[
        NODE,
        "fn keep(n : Node) : void {
            var xs : Node[] = new Node[1];
            xs[0] = n;
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0513), "{found:?}");
}

#[test]
fn test_shared_param_chosen_by_a_ternary_and_returned_is_accepted() {
    let found = codes(&program(&[
        NODE,
        "fn either(flag : bool, a : Shared<Node>, b : Shared<Node>) : Shared<Node> {
            return flag ? a : b;
        }",
    ]));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn test_shared_param_returned_from_if_branches_is_accepted() {
    let found = codes(&program(&[
        NODE,
        "fn pick(flag : bool, a : Shared<Node>, b : Shared<Node>) : Shared<Node> {
            if (flag) { return a; }
            return b;
        }",
    ]));
    assert!(found.is_empty(), "{found:?}");
}

// ---- what a launch may keep alive ----

#[test]
fn test_spawn_of_a_borrowed_param_is_refused() {
    let found = codes(&program(&[
        NODE,
        READ,
        "fn launch(n : Node) : i64 {
            let f : Future<i64> = spawn read(n);
            return await f;
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0509), "{found:?}");
}

#[test]
fn test_spawn_of_a_borrowed_param_through_a_let_alias_is_refused() {
    let found = codes(&program(&[
        NODE,
        READ,
        "fn launch(n : Node) : i64 {
            let m = n;
            let f : Future<i64> = spawn read(m);
            return await f;
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0509), "{found:?}");
}

#[test]
fn test_spawn_of_a_borrowed_param_inside_a_loop_is_refused() {
    let found = codes(&program(&[
        NODE,
        READ,
        "fn launch(n : Node) : i64 {
            var total : i64 = 0;
            for (i of 0..2) {
                let f : Future<i64> = spawn read(n);
                total = total + await f;
            }
            return total;
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0509), "{found:?}");
}

#[test]
fn test_thread_run_of_a_borrowed_param_is_refused() {
    let found = codes(&program(&[
        "use std::concurrent::Thread;
        use std::lang::IllegalStateException;\n",
        NODE,
        "fn work(n : Node) : void { let v : i64 = n.v; }
        fn launch(n : Node) : Thread ! IllegalStateException {
            return Thread::run(work, n);
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0509), "{found:?}");
}

#[test]
fn test_thread_run_with_one_borrowed_argument_among_own_ones_is_refused() {
    let found = codes(&program(&[
        "use std::concurrent::Thread;
        use std::lang::IllegalStateException;\n",
        NODE,
        "fn work(a : Node, b : Node) : void { let v : i64 = a.v + b.v; }
        fn launch(own a : Node, b : Node) : Thread ! IllegalStateException {
            return Thread::run(work, a, b);
        }",
    ]));
    assert!(found.contains(&ErrorCode::E0509), "{found:?}");
}

#[test]
fn test_thread_run_of_an_own_param_is_accepted() {
    let found = codes(&program(&[
        "use std::concurrent::Thread;
        use std::lang::IllegalStateException;\n",
        NODE,
        "fn work(n : Node) : void { let v : i64 = n.v; }
        fn launch(own n : Node) : Thread ! IllegalStateException {
            return Thread::run(work, n);
        }",
    ]));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn test_spawn_of_an_own_param_is_accepted() {
    let found = codes(&program(&[
        NODE,
        "fn read(own n : Node) : i64 { return n.v; }
        fn launch(own n : Node) : i64 {
            let f : Future<i64> = spawn read(own n);
            return await f;
        }",
    ]));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn test_spawn_of_a_shared_param_is_accepted() {
    let found = codes(&program(&[
        NODE,
        "fn read(n : Shared<Node>) : i64 { return n.v; }
        fn launch(n : Shared<Node>) : i64 {
            let f : Future<i64> = spawn read(n);
            return await f;
        }",
    ]));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn test_spawn_of_a_local_the_launcher_owns_is_accepted() {
    let found = codes(&program(&[
        NODE,
        READ,
        "fn launch() : i64 {
            let n : Node = new Node(1);
            let f : Future<i64> = spawn read(n);
            return await f;
        }",
    ]));
    assert!(found.is_empty(), "{found:?}");
}
