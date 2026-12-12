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
    constructor(v : i32) { self.v = v; }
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
    constructor(v : i32) { self.v = v; }
}
class Node {
    pub child : Child;
    constructor(v : i32) { self.child = new Child(v); }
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
