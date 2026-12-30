//! A fresh binding that leaves later in its block is released on the exits
//! before it leaves, and on none after, read off programs the real front end
//! produced.
//!
//! The run samples hold the raising path by allocation balance; these count the
//! releases a body carries, so the direction a sample cannot see is held too: a
//! release where the value left would be a free under its new holder.

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use super::{analyze_code, count_stmts};

/// How many object releases the named function's body carries.
fn object_releases(program: &HirProgram, function: &str) -> usize {
    count_stmts(program, function, |kind| {
        matches!(
            kind,
            HirStmtKind::DropOwnedObject { .. } | HirStmtKind::StackDtor { .. }
        )
    })
}

const LEAF: &str = "class Leaf {
    pub v : i32;
    Leaf(v : i32) { self.v = v; }
    drop() { self.v = 0; }
}
";

/// An early `return` that leaves without the binding releases it; the
/// `return` that hands it on does not.
#[test]
fn test_departing_early_return_before_the_departure_releases_once() {
    let source = format!(
        "{LEAF}
fn pick(x : i32) : Leaf {{
    let t = new Leaf(x);
    if (x < 0) {{ return new Leaf(0); }}
    return t;
}}
fn main() : i32 {{ let a = pick(1); return a.v; }}
"
    );
    let program = analyze_code(&source).expect("the fixture compiles");
    assert_eq!(object_releases(&program, "pick"), 1);
}

/// A task releases what each of its paths leaves behind, as the same function
/// called in place does. The task runs a copy of the function, cut at its wait.
#[test]
fn test_departing_task_with_two_returns_releases_the_other_object_on_each() {
    let source = format!(
        "{LEAF}
fn pick(x : i32) : Leaf {{
    let a = new Leaf(x);
    let b = new Leaf(2);
    sleep(1);
    if (x < 0) {{ return a; }}
    return b;
}}
fn main() : i32 {{ let task = spawn pick(1); let leaf = await task; return leaf.v; }}
"
    );
    let program = analyze_code(&source).expect("the fixture compiles");
    assert_eq!(object_releases(&program, "pick"), 2);
    assert_eq!(object_releases(&program, "pick$machine"), 2);
}

/// A binding that leaves inside a returned literal leaves on that path alone:
/// the other path releases it, whichever kind of literal took it out.
#[test]
fn test_departing_inside_a_returned_literal_releases_on_the_other_path() {
    let source = format!(
        "{LEAF}
struct Pack {{ pub leaf : Leaf; pub v : i32; }}
enum Slot {{ Full(Leaf), Empty }}
fn packed(x : i32) : Pack {{
    let a = new Leaf(x);
    if (x < 0) {{ return Pack {{ leaf: a, v: 1 }}; }}
    return Pack {{ leaf: new Leaf(2), v: 2 }};
}}
fn slotted(x : i32) : Slot {{
    let a = new Leaf(x);
    if (x < 0) {{ return Slot::Full(a); }}
    return Slot::Empty;
}}
fn main() : i32 {{ let p = packed(1); let s = slotted(1); return p.leaf.v; }}
"
    );
    let program = analyze_code(&source).expect("the fixture compiles");
    assert_eq!(object_releases(&program, "packed"), 1);
    assert_eq!(object_releases(&program, "slotted"), 1);
}

/// A binding returned with nothing before it owes no release in the body.
#[test]
fn test_departing_straight_return_releases_nothing() {
    let source = format!(
        "{LEAF}
fn make(x : i32) : Leaf {{
    var t = new Leaf(x);
    t.v = t.v + 1;
    return t;
}}
fn main() : i32 {{ let a = make(1); return a.v; }}
"
    );
    let program = analyze_code(&source).expect("the fixture compiles");
    assert_eq!(object_releases(&program, "make"), 0);
}

/// Returning a field that names storage is a statement the object may leave
/// through: releasing it there would free the child the caller receives.
#[test]
fn test_departing_returned_child_keeps_its_parent_unreleased() {
    let source = "class Child {
    pub v : i32;
    Child(v : i32) { self.v = v; }
}
class Node {
    pub child : Child;
    Node(v : i32) { self.child = new Child(v); }
}
fn child_of(v : i32) : Child {
    let t = new Node(v);
    if (v < 0) { return new Child(0); }
    return t.child;
}
fn main() : i32 { let c = child_of(7); return c.v; }
";
    let program = analyze_code(source).expect("the fixture compiles");
    assert_eq!(
        object_releases(&program, "child_of"),
        1,
        "only the early return, which leaves without the child, releases the node"
    );
}

/// A variable lent to a task, then given another object: the frame releases both
/// once the task has ended, and a task that waits is no other holder.
#[test]
fn test_rebound_object_lent_to_an_awaited_task_releases_both_objects() {
    let waits = "sleep(1); return leaf.v;";
    let runs_through = "return leaf.v;";
    for body in [waits, runs_through] {
        let source = format!(
            "{LEAF}
fn read(leaf : Leaf) : i32 {{ {body} }}
fn rebound() : i32 {{
    var leaf = new Leaf(5);
    let task = spawn read(leaf);
    leaf = new Leaf(9);
    return await task;
}}
fn main() : i32 {{ return rebound(); }}
"
        );
        let program = analyze_code(&source).expect("the fixture compiles");
        assert_eq!(object_releases(&program, "rebound"), 2, "{body}");
    }
}
