//! A struct field replaced inside a loop, a branch or twice, and a scalar field
//! written through a struct, read off real front-end output.
//!
//! A store into a struct field releases the struct it displaces. A store into a
//! scalar field of the same struct displaces nothing and releases nothing, so the
//! same holder answers differently for the two shapes.

use axle_hir::stmt::HirStmtKind;

use crate::tests;

const HOLDER: &str = "class Node { pub v : i32; Node(v : i32) { self.v = v; } }
struct Pack { pub node : Node; pub k : i32; }
struct Deep { pub pack : Pack; }
class Holder {
    pub kept : Pack;
    pub deep : Deep;
    Holder() {
        self.kept = Pack { node: new Node(1), k: 0 };
        self.deep = Deep { pack: Pack { node: new Node(1), k: 0 } };
    }
}
";

const MAIN: &str = "\nfn main() : i32 { return 0; }";

/// How many struct releases (`StackDtor`) the named function's body holds, in a
/// program made of the holder and `user`.
fn struct_releases_in(function: &str, user: &str) -> usize {
    let source = format!("{HOLDER}{user}{MAIN}");
    let program = tests::analyze_code_uninlined(&source);
    tests::count_stmts(&program, function, |kind| {
        matches!(kind, HirStmtKind::StackDtor { .. })
    })
}

#[test]
fn test_struct_field_replaced_in_a_loop_releases_the_displaced_struct() {
    let user = "fn replaceLoop(mut h : Holder, n : i32) : void {
    var i : i32 = 0;
    while (i < n) {
        h.kept = Pack { node: new Node(i), k: i };
        i = i + 1;
    }
}";
    assert_eq!(struct_releases_in("replaceLoop", user), 1);
}

#[test]
fn test_struct_field_replaced_under_a_branch_releases_the_displaced_struct() {
    let user = "fn replaceIf(mut h : Holder, c : bool) : void {
    if (c) { h.kept = Pack { node: new Node(2), k: 1 }; }
}";
    assert_eq!(struct_releases_in("replaceIf", user), 1);
}

/// Each store displaces a different struct, so each one is released.
#[test]
fn test_struct_field_replaced_twice_releases_each_displaced_struct() {
    let user = "fn replaceTwice(mut h : Holder) : void {
    h.kept = Pack { node: new Node(2), k: 1 };
    h.kept = Pack { node: new Node(3), k: 2 };
}";
    assert_eq!(struct_releases_in("replaceTwice", user), 2);
}

#[test]
fn test_struct_field_scalar_written_through_a_struct_releases_nothing() {
    let cases = [
        ("setK", "fn setK(mut h : Holder) : void { h.kept.k = 9; }"),
        (
            "setDeepK",
            "fn setDeepK(mut h : Holder) : void { h.deep.pack.k = 3; }",
        ),
    ];
    for (function, user) in cases {
        assert_eq!(struct_releases_in(function, user), 0, "{user}");
    }
    let replacing = "fn replaceIf(mut h : Holder, c : bool) : void {
    if (c) { h.kept = Pack { node: new Node(2), k: 1 }; }
}";
    assert_eq!(struct_releases_in("replaceIf", replacing), 1);
}

/// A loop that only counts holds no struct, so it releases none.
#[test]
fn test_struct_loop_with_only_scalars_releases_nothing() {
    let user = "fn scalarLoop(n : i32) : void {
    var i : i32 = 0;
    while (i < n) { i = i + 1; }
}";
    let replacing = "fn replaceLoop(mut h : Holder, n : i32) : void {
    var i : i32 = 0;
    while (i < n) {
        h.kept = Pack { node: new Node(i), k: i };
        i = i + 1;
    }
}";
    assert_eq!(struct_releases_in("scalarLoop", user), 0);
    assert_eq!(struct_releases_in("replaceLoop", replacing), 1);
}
