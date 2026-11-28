//! A store into a borrowed parameter hands the body a value it owns.
//!
//! The caller keeps (and releases) what it passed; only the name inside the
//! callee is rebound. So the callee must release each value it stored itself and
//! never the caller's, whichever path ran. Arrays carry a value check as well as
//! a balance, objects count their `drop()` calls (`assert_drop_count`), and the
//! shapes whose store is not provably on every path or whose value leaves the
//! body are held to the safe direction: never more releases than allocations.

use axle_codegen::OptLevel;

use super::alloc_stats::{build_source_and_run_at, tally_at, AllocCounter};
use super::drop_support::assert_drop_count;

/// The exit code a program answers when every value it checks is right.
const ANSWER: i32 = 0;

/// Build `source` at `O0` and require as many releases as allocations, then run
/// it at `O0` and `O2` and require [`ANSWER`].
fn assert_balanced_and_correct(tag: &str, source: &str) {
    let (allocs, frees) = tally_at(source, tag, OptLevel::O0);
    assert_eq!(
        allocs, frees,
        "{tag}: {allocs} allocations, {frees} releases at O0"
    );
    assert_answers(tag, source);
}

/// Require never more releases than allocations, and [`ANSWER`] at `O0` and `O2`:
/// a release of the caller's value, or of one twice, is a wrong exit code or a
/// release with no allocation behind it.
fn assert_released_at_most_once(tag: &str, source: &str) {
    let (allocs, frees) = tally_at(source, tag, OptLevel::O0);
    assert!(
        frees <= allocs,
        "{tag}: {frees} releases for {allocs} allocations at O0"
    );
    assert_answers(tag, source);
}

fn assert_answers(tag: &str, source: &str) {
    for level in [OptLevel::O0, OptLevel::O2] {
        let (code, stderr) = build_source_and_run_at(source, AllocCounter::Uncounted, tag, level);
        assert_eq!(
            code,
            Some(ANSWER),
            "{tag}: a value was read after its release at {level:?}\n{stderr}"
        );
    }
}

#[test]
fn test_borrowed_array_param_reassigned_once_releases_the_new_array() {
    assert_balanced_and_correct(
        "borrowed_array_once",
        "fn f(a : i32[]) : i32 {
    var curA = a;
    var b = curA;
    curA = new i32[1];
    return b[0] + (curA.length as i32);
}
fn main() : i32 {
    var x : i32[] = new i32[4];
    x[0] = 7;
    return f(x) - 8;
}
",
    );
}

#[test]
fn test_borrowed_array_param_reassigned_twice_releases_each_new_array_once() {
    assert_balanced_and_correct(
        "borrowed_array_twice",
        "fn f(a : i32[]) : i32 {
    var curA = a;
    curA = new i32[2];
    curA = new i32[3];
    return curA.length as i32;
}
fn main() : i32 {
    var x : i32[] = new i32[4];
    x[0] = 7;
    return f(x) - 3;
}
",
    );
}

#[test]
fn test_borrowed_array_param_reassigned_and_returned_is_released_at_most_once() {
    assert_released_at_most_once(
        "borrowed_array_returned",
        "fn f(a : i32[]) : i32[] {
    var curA = a;
    curA = new i32[2];
    return curA;
}
fn main() : i32 {
    var x : i32[] = new i32[4];
    x[0] = 7;
    let r : i32[] = f(x);
    return (r.length as i32) - 2;
}
",
    );
}

#[test]
fn test_borrowed_array_param_reassigned_under_a_branch_never_releases_the_callers_array() {
    assert_released_at_most_once(
        "borrowed_array_branch",
        "fn f(a : i32[], c : bool) : i32 {
    var curA = a;
    if (c) { curA = new i32[1]; }
    return curA.length as i32;
}
fn main() : i32 {
    var x : i32[] = new i32[4];
    x[0] = 7;
    if (f(x, false) != 4) { return 1; }
    if (f(x, true) != 1) { return 2; }
    return 0;
}
",
    );
}

#[test]
fn test_borrowed_object_param_reassigned_once_destroys_the_new_object() {
    assert_drop_count(
        "borrowed_object_once",
        2,
        r#"
fn replace(n : Node, log : Shared<Log>) : void { var curN = n; curN = new Node(2, log); }
fn scenario(log : Shared<Log>) : void {
    let c : Node = new Node(1, log);
    replace(c, log);
}
"#,
    );
}

#[test]
fn test_borrowed_object_param_reassigned_twice_destroys_each_new_object_once() {
    assert_drop_count(
        "borrowed_object_twice",
        3,
        r#"
fn replace(n : Node, log : Shared<Log>) : void {
    var curN = n;
    curN = new Node(2, log);
    curN = new Node(3, log);
}
fn scenario(log : Shared<Log>) : void {
    let c : Node = new Node(1, log);
    replace(c, log);
}
"#,
    );
}
