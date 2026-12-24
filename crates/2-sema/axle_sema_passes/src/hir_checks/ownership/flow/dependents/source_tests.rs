//! Source-level tests: each program goes through the real front end, so the
//! edges are the ones lowering produces, and each refusal is paired with an
//! acceptance over a near-identical program.

use crate::error::ErrorCode;
use crate::tests::{accepts, refusals};

const CLASSES: &str = r#"
class Node {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
    pub fn me(self) : Node { return self; }
    pub fn fresh(self) : Node { return new Node(self.v); }
    pub fn value(self) : i32 { return self.v; }
}
class Holder {
    pub n : Node;
    pub tag : i32;
    constructor(own n : Node) { self.n = n; self.tag = 0; }
    pub fn get(self) : Node { return self.n; }
}
fn pick(h : Holder) : Node { return h.n; }
"#;

/// A source whose `main` is `body`, refused with `E0506` and nothing else.
fn assert_read_after_release(body: &str) {
    let source = format!("{CLASSES}\nfn main() : i32 {{\n{body}\n}}\n");
    let codes = refusals(&source);
    assert!(!codes.is_empty(), "the source must be refused");
    assert!(
        codes.iter().all(|code| *code == ErrorCode::E0506),
        "{codes:?}"
    );
}

fn assert_accepted(body: &str) {
    let source = format!("{CLASSES}\nfn main() : i32 {{\n{body}\n}}\n");
    assert!(accepts(&source), "{:?}", refusals(&source));
}

#[test]
fn test_read_of_a_let_alias_after_the_drop_of_the_original_is_e0506() {
    assert_read_after_release("var a : Node = new Node(1); let b = a; drop a; return b.v;");
}

#[test]
fn test_read_of_the_original_after_the_drop_of_a_let_alias_is_e0506() {
    assert_read_after_release("var a : Node = new Node(1); let b = a; drop b; return a.v;");
}

#[test]
fn test_read_of_an_assignment_alias_after_the_drop_is_e0506() {
    assert_read_after_release(
        "var a : Node = new Node(1); var b : Node = new Node(2); b = a; drop a; return b.v;",
    );
}

#[test]
fn test_read_of_a_second_alias_after_the_drop_is_e0506() {
    assert_read_after_release(
        "var a : Node = new Node(1); let b = a; let c = b; drop a; return c.v;",
    );
}

#[test]
fn test_read_of_a_field_object_after_the_drop_of_its_owner_is_e0506() {
    assert_read_after_release(
        "var h : Holder = new Holder(new Node(1)); let b = h.n; drop h; return b.v;",
    );
}

#[test]
fn test_read_of_a_getter_result_returning_self_after_the_drop_is_e0506() {
    assert_read_after_release("var a : Node = new Node(1); let b = a.me(); drop a; return b.v;");
}

#[test]
fn test_read_of_a_getter_result_returning_a_field_after_the_drop_is_e0506() {
    assert_read_after_release(
        "var h : Holder = new Holder(new Node(1)); let b = h.get(); drop h; return b.v;",
    );
}

#[test]
fn test_read_of_a_free_function_result_after_the_drop_is_e0506() {
    assert_read_after_release(
        "var h : Holder = new Holder(new Node(1)); let b = pick(h); drop h; return b.v;",
    );
}

#[test]
fn test_read_of_the_alias_before_the_drop_is_accepted() {
    assert_accepted("var a : Node = new Node(1); let b = a; let n = b.v; drop a; return n;");
}

#[test]
fn test_alias_rebound_to_a_fresh_object_before_the_drop_is_accepted() {
    assert_accepted(
        "var a : Node = new Node(1); var b : Node = a; b = new Node(7); drop a; return b.v;",
    );
}

#[test]
fn test_original_rebound_before_the_drop_of_its_old_alias_is_accepted() {
    assert_accepted(
        "var a : Node = new Node(1); let old = a; a = new Node(2); drop old; return a.v;",
    );
}

#[test]
fn test_getter_returning_a_fresh_object_names_no_storage_of_the_receiver() {
    assert_accepted("var a : Node = new Node(1); let b = a.fresh(); drop a; return b.v;");
}

#[test]
fn test_getter_returning_a_scalar_names_no_storage_of_the_receiver() {
    assert_accepted("var a : Node = new Node(1); let n = a.value(); drop a; return n;");
}
