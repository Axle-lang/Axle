//! An array held across a `try` that has a `finally`, a `defer` on an object, and the
//! environment of a closure, read off front-end programs.

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use crate::tests::{self, array_releases_in};

const RES: &str = "class Res { pub(file) v : i64[]; Res(n : i64) { self.v = new i64[n]; } pub fn close(self) : void { } }\n";
const MAIN: &str = "fn main() : i32 { return 0; }\n";

/// An array held across a `try` with a `finally` is released on the `catch`
/// return and on the fall-through after the block: two exits, two releases. The
/// pinned straight-line twin is released once.
#[test]
fn test_array_held_across_try_and_finally_is_released_on_both_exits() {
    let guarded = "fn guarded(n : i64) : i64 {
    var a : i64[] = new i64[n];
    let pa : i64[] = a;
    try {
        throw IllegalArgumentException(\"x\");
    } catch e : IllegalArgumentException {
        return 1;
    } finally {
        a[0] = 2;
    }
    return a[0];
}
";
    let straight = "fn straight(n : i64) : i64 {
    var a : i64[] = new i64[n];
    let pa : i64[] = a;
    a[0] = 2;
    return a[0];
}
";
    assert_eq!(array_releases_in("guarded", guarded), 2);
    assert_eq!(array_releases_in("straight", straight), 1);
}

/// A `defer` on a method of an object releases the object's teardown once, at the
/// scope end, alongside the read it guards.
#[test]
fn test_object_with_a_deferred_close_is_torn_down_once() {
    let program: HirProgram = tests::analyze_code_uninlined(&format!(
        "{RES}fn withDefer(n : i64) : i64 {{
    var r : Res = new Res(n);
    defer r.close();
    return r.v[0];
}}
{MAIN}"
    ));
    let teardowns = tests::count_stmts(&program, "withDefer", |kind| {
        matches!(kind, HirStmtKind::StackDtor { .. })
    });
    assert_eq!(teardowns, 1);
}

/// A closure that captures a scalar is released by the function that holds it,
/// once; the function that only returns the closure releases nothing.
#[test]
fn test_closure_held_by_a_caller_is_released_once_by_the_caller() {
    let body = "fn adder(k : i64) : (i64) => i64 {
    return (x : i64) => x + k;
}
fn useAdd(n : i64) : i64 {
    let add : (i64) => i64 = adder(n);
    return add(2);
}
";
    let program: HirProgram = tests::analyze_code_uninlined(&format!("{body}{MAIN}"));
    let released = |function: &str| {
        tests::count_stmts(&program, function, |kind| {
            matches!(kind, HirStmtKind::DropClosureEnv { .. })
        })
    };
    assert_eq!(released("adder"), 0);
    assert_eq!(released("useAdd"), 1);
}
