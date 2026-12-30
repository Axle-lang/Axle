//! A value read out of a variable that was given away on some paths survives the store
//! that replaces the variable.
//!
//! ```text
//!  var h = new Hold(1);
//!  if (c) { eat(own h); h = new Hold(2); }      h carries a flag from here on
//!  let n = h.node;
//!  h = new Hold(3);                             may not free the node under n
//! ```
//!
//! Each case runs with the branch taken and not taken, and answers for both. Every object
//! overwrites its number when it is dropped, and the freed blocks are filled again before
//! the read: a node released too early answers with another number. The counted allocator
//! stops the program on a second release.

use axle_codegen::OptLevel;

use super::alloc_stats::{build_source_and_run_at, AllocCounter};

const PRELUDE: &str = r#"
class Node {
    pub v : i32;
    Node(v : i32) { self.v = v; }
    drop() { self.v = -7; }
}

class Hold {
    pub node : Node;
    Hold(v : i32) { self.node = new Node(v); }
}

@inline(never)
fn eat(own h : Hold) : i32 { return h.node.v; }

@inline(never)
fn keep(own n : Node) : i32 { return n.v; }

/// Takes back the blocks a release left, so that a dangling read is seen.
@inline(never)
fn churn() : i32 {
    var t = 0;
    for i of 0..20 {
        let z = new Node(40 + i);
        t = t + z.v;
    }
    return t;
}
"#;

/// `h`, which holds node 2 once it was given away and node 1 otherwise.
const FLAGGED: &str = "var h = new Hold(1); if (c) { eat(own h); h = new Hold(2); }";

/// `job(true) * 10 + job(false)` when `job` answers with the number of the kept node.
const KEPT: i32 = 21;

/// `body` answers, after [`FLAGGED`], with the number of the node `h` held first.
fn assert_kept(tag: &str, body: &str) {
    let source = format!(
        "{PRELUDE}
fn job(c : bool) : i32 {{ {FLAGGED} {body} }}
fn main() : i32 {{ return job(true) * 10 + job(false); }}
"
    );
    for level in [OptLevel::O0, OptLevel::O2] {
        let (code, stderr) = build_source_and_run_at(
            &source,
            AllocCounter::Counted,
            &format!("flagged_owner_{tag}"),
            level,
        );
        assert_eq!(code, Some(KEPT), "{tag} at {level:?}\n{stderr}");
    }
}

#[test]
fn test_part_read_past_the_store_stays_valid() {
    assert_kept(
        "part",
        "let n = h.node; h = new Hold(3); churn(); return n.v;",
    );
    assert_kept(
        "second_name",
        "let n = h.node; let m = n; h = new Hold(3); churn(); return m.v;",
    );
    assert_kept(
        "under_a_choice",
        "let n = h.node.v > 0 ? h.node : new Node(9); h = new Hold(3); churn(); return n.v;",
    );
}

#[test]
fn test_part_read_on_later_turns_stays_valid() {
    assert_kept(
        "turns",
        "let n = h.node; var s = 0;
         for i of 0..3 { s = n.v; h = new Hold(10 + i); churn(); } return s;",
    );
}

#[test]
fn test_part_read_by_a_handler_stays_valid() {
    assert_kept(
        "handler",
        "let n = h.node;
         try { h = new Hold(3); churn(); throw Exception(\"m\"); } catch e : Exception { return n.v; }",
    );
}

#[test]
fn test_part_given_to_an_owner_is_released_by_it_alone() {
    let keeper = "var k = new Hold(7);";
    assert_kept(
        "stored",
        &format!("{keeper} k.node = h.node; h = new Hold(3); churn(); return k.node.v;"),
    );
    assert_kept(
        "stored_by_name",
        &format!("{keeper} let n = h.node; k.node = n; h = new Hold(3); churn(); return k.node.v;"),
    );
    assert_kept(
        "stored_later",
        &format!("{keeper} let n = h.node; h = new Hold(3); k.node = n; churn(); return k.node.v;"),
    );
    assert_kept(
        "given",
        "let n = h.node; h = new Hold(3); churn(); return keep(own n);",
    );
}
