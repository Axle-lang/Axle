//! Which `own` parameters get a local of their own, and what every exit of the
//! body then releases, read back off real programs.

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use crate::tests;

/// The class the parameters below hold, and a function that takes one.
const NODE: &str = "class Node { pub v : i32; Node(v : i32) { self.v = v; } }
fn eat(own n : Node) : i32 { return n.v; }
";

fn compiled(function: &str) -> HirProgram {
    tests::analyze_code_uninlined(&format!("{NODE}{function}\n"))
}

/// How many release statements `f` carries, `f` being the text of `function`.
fn releases_in(function: &str) -> usize {
    tests::count_stmts(&compiled(function), "f", |kind| {
        matches!(
            kind,
            HirStmtKind::DropOwnedObject { .. }
                | HirStmtKind::FreeArray { .. }
                | HirStmtKind::DropArray { .. }
        )
    })
}

/// Two parameters, one of them returned by each exit: each exit releases the
/// other, though nothing in the body can raise.
#[test]
fn test_own_param_binding_each_return_releases_the_parameter_it_leaves() {
    let function =
        "fn f(own a : Node, own b : Node, k : bool) : Node { if (k) { return a; } return b; }";
    assert_eq!(releases_in(function), 2);
}

/// The same for a buffer of numbers.
#[test]
fn test_own_param_binding_each_return_releases_the_array_it_leaves() {
    let function =
        "fn f(own a : i32[], own b : i32[], k : bool) : i32[] { if (k) { return a; } return b; }";
    assert_eq!(releases_in(function), 2);
}

/// Three exits, each keeping one parameter and releasing the two others.
#[test]
fn test_own_param_binding_three_exits_release_the_two_they_leave() {
    let function = "fn f(own a : Node, own b : Node, own c : Node, k : i32) : Node {
    if (k == 0) { return a; }
    if (k == 1) { return b; }
    return c;
}";
    assert_eq!(releases_in(function), 6);
}

/// An exit written ahead of the one that hands the value on.
#[test]
fn test_own_param_binding_an_exit_ahead_of_the_departure_releases() {
    let function =
        "fn f(own a : Node, k : i32) : Node | null { if (k > 0) { return null; } return a; }";
    assert_eq!(releases_in(function), 1);
}

/// A `return` inside a loop: the exit past the loop still holds the value.
#[test]
fn test_own_param_binding_a_return_in_a_loop_leaves_the_exit_past_it_owing() {
    let function = "fn f(own a : Node, n : i32) : Node | null {
    for (i of 0..4) { if (i == n) { return a; } }
    return null;
}";
    assert_eq!(releases_in(function), 1);
}

/// A value every exit hands on is released by none of them.
#[test]
fn test_own_param_binding_a_value_every_exit_hands_on_is_never_released() {
    for function in [
        "fn f(own a : Node) : Node { return a; }",
        "fn f(own a : Node) : i32 { return eat(own a); }",
        "fn f(own a : Node, k : bool) : Node { if (k) { return a; } return a; }",
        "fn f(own a : i32[]) : i32[] { return a; }",
    ] {
        assert_eq!(releases_in(function), 0, "{function}");
    }
}

/// A body whose every path hands the value on by its only statement needs no
/// name for it: the parameter is read in place.
#[test]
fn test_own_param_binding_a_plain_hand_on_mints_no_local() {
    for function in [
        "fn f(own a : Node) : Node { return a; }",
        "fn f(own a : i32[]) : i32[] { return a; }",
    ] {
        let program = compiled(function);
        assert!(
            tests::user_fn(&program, "f").locals.is_empty(),
            "{function}"
        );
    }
}

/// Given away in a branch that goes on: only a flag knows, so the release at
/// the end reads one.
#[test]
fn test_own_param_binding_a_gift_in_a_branch_that_goes_on_is_flagged() {
    let program =
        compiled("fn f(own a : Node, k : bool) : i32 { if (k) { eat(own a); } return 3; }");
    let guarded = tests::count_stmts(&program, "f", |kind| {
        matches!(kind, HirStmtKind::If(guard)
            if matches!(guard.then_block.stmts.as_slice(),
                [only] if matches!(only.kind, HirStmtKind::DropOwnedObject { .. })))
    });
    assert_eq!(guarded, 1);
}

/// The caller releases what it lent: a borrowed parameter beside an `own` one
/// gets no local.
#[test]
fn test_own_param_binding_a_borrowed_parameter_is_never_bound() {
    let function = "fn f(a : Node, own b : Node, k : bool) : i32 { if (k) { return a.v; } return eat(own b); }";
    let program = compiled(function);
    let owned: Vec<&str> = tests::user_fn(&program, "f")
        .locals
        .iter()
        .map(|local| local.name.as_str())
        .filter(|name| name.starts_with("__owned_"))
        .collect();
    assert_eq!(owned, ["__owned_b"]);
}
