//! What a function stores over a `mut` parameter is the caller's once it returns.
//!
//! `t = made;` writes the caller's own tuple, so the object `made` holds leaves the
//! function with it. A release at the exit of the function frees it under the caller,
//! who then reads a dead object and releases it a second time.
//!
//! ```text
//!  caller   var t = (new Node(1), 1);  overwrite(mut t);   t.0.v is 5
//!                │                         ▲
//!  callee        └── the same tuple ── t = made;           no release of made
//! ```
//!
//! The displaced object is kept, which is a leak: these programs are held to their
//! answers and not to their balance.

use axle_codegen::OptLevel;

use super::alloc_stats::{build_source_and_run_at, AllocCounter};

/// What the caller reads out of its tuple when the object stored there is alive.
const STORED: i32 = 5;

const PRELUDE: &str = r#"
class Node {
    pub v : i32;
    Node(v : i32) { self.v = v; }
    drop() { self.v = -7; }
}

/// Fill the blocks a wrong release would have given back.
fn churn() : void {
    for i of 0..8 {
        let n = new Node(90 + i);
        if (n.v < 0) { println("dead"); }
    }
}
"#;

/// Run a caller whose tuple `overwrite`, of body `body`, stores over, at both levels.
fn assert_stored(case: &str, body: &str) {
    let source = format!(
        "{PRELUDE}
@inline(never)
fn overwrite(mut t : (Node, i32), c : bool) : void {{
    {body}
}}
fn main() : i32 {{
    var t = (new Node(1), 1);
    overwrite(mut t, true);
    churn();
    return t.0.v;
}}
"
    );
    for level in [OptLevel::O0, OptLevel::O2] {
        let tag = format!("stored_over_a_mut_parameter_{case}_{level:?}");
        let (exit, stderr) = build_source_and_run_at(&source, AllocCounter::Counted, &tag, level);
        assert_eq!(exit, Some(STORED), "{case} at {level:?}: {stderr}");
    }
}

#[test]
fn test_value_stored_over_a_mut_parameter_from_a_name_is_the_callers() {
    assert_stored("name", "let made = (new Node(5), 2); t = made;");
}

#[test]
fn test_value_stored_over_a_mut_parameter_from_an_object_in_a_literal_is_the_callers() {
    assert_stored("literal", "let node = new Node(5); t = (node, 2);");
}

#[test]
fn test_value_stored_over_a_mut_parameter_from_a_choice_of_names_is_the_callers() {
    assert_stored(
        "choice",
        "let a = (new Node(5), 2); let b = (new Node(6), 3); t = c ? a : b;",
    );
}

#[test]
fn test_value_stored_over_a_mut_parameter_on_one_path_is_the_callers() {
    assert_stored("path", "let made = (new Node(5), 2); if (c) { t = made; }");
}

#[test]
fn test_value_stored_over_a_mut_parameter_at_each_turn_is_the_callers() {
    assert_stored(
        "loop",
        "for i of 0..3 { let made = (new Node(3 + i), 2); t = made; }",
    );
}

#[test]
fn test_value_stored_over_a_mut_parameter_and_put_back_is_still_the_callers() {
    assert_stored(
        "back",
        "t = (new Node(5), 2); t = c ? t : (new Node(6), 3);",
    );
}
