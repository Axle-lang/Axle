//! A value that picks among several objects, and a temporary handed to a
//! constructor that only reads it: each owes exactly one release, and an arm or
//! a temporary nobody names is released by nobody.
//!
//! The first half binds a `?:` or a `match` and moves it through the positions
//! an owner can sit in — a `let`, a loop turn, a `return`, an argument, an early
//! exit, an unwinding throw. The second half is the constructor argument: a
//! temporary a constructor reads is the caller's to release, one it parks is the
//! object's. Every program is held to as many releases as allocations.

use super::drop_support::assert_drop_count;

#[test]
fn test_ternary_binds_one_object_per_taken_arm() {
    assert_drop_count(
        "branch_ternary_binds_one_object",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    let c = true;
    let n : Node = c ? new Node(1, log) : new Node(2, log);
    let d = false;
    let m : Node = d ? new Node(3, log) : new Node(4, log);
}
"#,
    );
}

#[test]
fn test_ternary_in_a_loop_releases_each_turn() {
    assert_drop_count(
        "branch_ternary_in_a_loop",
        3,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut i = 0;
    while (i < 3) {
        let n : Node = i % 2 == 0 ? new Node(i, log) : new Node(i + 5, log);
        i = i + 1;
    }
}
"#,
    );
}

#[test]
fn test_nested_ternary_binds_one_object() {
    assert_drop_count(
        "branch_nested_ternary",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    let c = true;
    let d = false;
    let n : Node = c ? new Node(1, log) : (d ? new Node(2, log) : new Node(3, log));
}
"#,
    );
}

#[test]
fn test_match_binds_one_object() {
    assert_drop_count(
        "branch_match_binds_one_object",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    let k = 1;
    let n : Node = match k { 1 => new Node(1, log), _ => new Node(2, log) };
}
"#,
    );
}

#[test]
fn test_match_in_a_loop_releases_each_turn() {
    assert_drop_count(
        "branch_match_in_a_loop",
        4,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut i = 0;
    while (i < 4) {
        let n : Node = match i { 0 => new Node(0, log), _ => new Node(i, log) };
        i = i + 1;
    }
}
"#,
    );
}

#[test]
fn test_ternary_returned_from_a_function_is_released_by_the_caller() {
    assert_drop_count(
        "branch_ternary_returned",
        2,
        r#"
fn pick(c : bool, log : Shared<Log>) : Node { return c ? new Node(1, log) : new Node(2, log); }
fn scenario(log : Shared<Log>) : void {
    let a : Node = pick(true, log);
    let b : Node = pick(false, log);
}
"#,
    );
}

#[test]
fn test_match_returned_from_a_function_is_released_by_the_caller() {
    assert_drop_count(
        "branch_match_returned",
        2,
        r#"
fn pick(k : i32, log : Shared<Log>) : Node {
    return match k { 1 => new Node(1, log), _ => new Node(2, log) };
}
fn scenario(log : Shared<Log>) : void {
    let a : Node = pick(1, log);
    let b : Node = pick(2, log);
}
"#,
    );
}

#[test]
fn test_ternary_passed_as_an_argument_is_released_by_the_caller() {
    assert_drop_count(
        "branch_ternary_as_an_argument",
        1,
        r#"
fn peek(n : Node) : i32 { return n.v; }
fn scenario(log : Shared<Log>) : void {
    let c = true;
    let v : i32 = peek(c ? new Node(1, log) : new Node(2, log));
}
"#,
    );
}

#[test]
fn test_ternary_is_released_on_an_early_return() {
    assert_drop_count(
        "branch_ternary_early_return",
        1,
        r#"
fn run(c : bool, log : Shared<Log>) : i32 {
    let n : Node = c ? new Node(1, log) : new Node(2, log);
    if (c) { return 1; }
    return 2;
}
fn scenario(log : Shared<Log>) : void { let r = run(true, log); }
"#,
    );
}

#[test]
fn test_ternary_is_released_when_an_exception_unwinds() {
    assert_drop_count(
        "branch_ternary_unwinds",
        1,
        r#"
exception Boom : RuntimeException { constructor(m : string) { super(m); } }
fn risky(log : Shared<Log>) : void ! Boom {
    let c = true;
    let n : Node = c ? new Node(1, log) : new Node(2, log);
    throw Boom("x");
}
fn scenario(log : Shared<Log>) : void {
    try { risky(log); } catch e : Boom { }
}
"#,
    );
}

/// A constructor that reads `t.v` and keeps nothing lends its argument.
const READING_HOLDER: &str = r#"
class Holder { pub n : i32; constructor(t : Tag) { self.n = t.v; } }
fn make(v : i32, log : Shared<Log>) : Tag { return new Tag(v, log); }
"#;

#[test]
fn test_temporary_passed_to_a_reading_constructor_is_released() {
    assert_drop_count(
        "branch_ctor_reads_a_temporary",
        5,
        &format!(
            r#"{READING_HOLDER}
fn scenario(log : Shared<Log>) : void {{ let h : Holder = new Holder(new Tag(5, log)); }}
"#
        ),
    );
}

#[test]
fn test_call_result_passed_to_a_reading_constructor_is_released() {
    assert_drop_count(
        "branch_ctor_reads_a_call_result",
        5,
        &format!(
            r#"{READING_HOLDER}
fn scenario(log : Shared<Log>) : void {{ let h : Holder = new Holder(make(5, log)); }}
"#
        ),
    );
}

#[test]
fn test_temporaries_of_a_reading_constructor_in_a_loop_release_each_turn() {
    assert_drop_count(
        "branch_ctor_reads_a_temporary_in_a_loop",
        12,
        &format!(
            r#"{READING_HOLDER}
fn scenario(log : Shared<Log>) : void {{
    for (i of 0..3) {{ let h : Holder = new Holder(new Tag(i, log)); }}
}}
"#
        ),
    );
}

#[test]
fn test_nested_reading_constructors_release_the_innermost_temporary() {
    assert_drop_count(
        "branch_nested_reading_constructors",
        5,
        r#"
class Mid { pub n : i32; constructor(t : Tag) { self.n = t.v; } }
class Outer { pub n : i32; constructor(m : Mid) { self.n = m.n; } }
fn scenario(log : Shared<Log>) : void {
    let o : Outer = new Outer(new Mid(new Tag(5, log)));
}
"#,
    );
}

/// The controls: an `own` parameter takes the temporary, so the caller names
/// nothing and the object that took it releases it once.
#[test]
fn test_temporary_an_own_constructor_parameter_parks_is_released_once() {
    assert_drop_count(
        "branch_ctor_parks_a_temporary",
        5,
        r#"
class Keeper { t : Tag; constructor(own t : Tag) { self.t = t; } }
fn scenario(log : Shared<Log>) : void { let k : Keeper = new Keeper(new Tag(5, log)); }
"#,
    );
}

#[test]
fn test_temporary_an_own_constructor_parameter_only_reads_is_released_once() {
    assert_drop_count(
        "branch_ctor_takes_a_temporary",
        5,
        r#"
class Taker { pub n : i32; constructor(own t : Tag) { self.n = t.v; } }
fn scenario(log : Shared<Log>) : void { let k : Taker = new Taker(new Tag(5, log)); }
"#,
    );
}
