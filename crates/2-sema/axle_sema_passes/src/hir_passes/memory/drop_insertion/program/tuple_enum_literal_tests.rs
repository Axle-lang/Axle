//! A tuple and an enum built with an array or an object inside release it through
//! the teardown of the literal, read off front-end programs.

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use crate::tests;

const NODE: &str = "class Node { pub v : i32; Node(v : i32) { self.v = v; } }
enum Slot {
    Full(Node),
    Empty,
}
";

const MAIN: &str = "fn main() : i32 { return 0; }\n";

/// How many teardowns of a struct or tuple (`StackDtor`) the named function holds.
fn teardowns_in(function: &str, body: &str) -> usize {
    let source = format!("{NODE}{body}{MAIN}");
    let program: HirProgram = tests::analyze_code(&source).expect("the fixture analyses");
    tests::count_stmts(&program, function, |kind| {
        matches!(kind, HirStmtKind::StackDtor { .. })
    })
}

/// How many enum payload releases (`DropEnumPayload`) the named function holds.
fn payload_releases_in(function: &str, body: &str) -> usize {
    let program: HirProgram = tests::analyze_code_uninlined(&format!("{NODE}{body}{MAIN}"));
    tests::count_stmts(&program, function, |kind| {
        matches!(kind, HirStmtKind::DropEnumPayload { .. })
    })
}

/// A tuple holding a fresh array is torn down once, at the scope end, and the
/// scalar it also holds is not a release of its own.
#[test]
fn test_tuple_holding_a_fresh_array_is_torn_down_once() {
    let body = "fn pairOf(n : i64) : i64 {
    let t = (new i64[n], 1);
    return t.1;
}
";
    assert_eq!(teardowns_in("pairOf", body), 1);
}

/// An enum whose first variant holds an object releases that payload at the scope
/// end, once: the `Slot::Full` arm reads the payload by name and the enum owns it.
#[test]
fn test_enum_literal_payload_is_released_once_at_the_scope_end() {
    let body = "fn enumLit(n : i32) : i32 {
    let s : Slot = Slot::Full(new Node(n));
    return match (s) {
        Slot::Full(k) => k.v,
        Slot::Empty => 0,
    };
}
";
    assert_eq!(payload_releases_in("enumLit", body), 1);
}
