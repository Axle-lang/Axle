//! Which lent operands get a name of their own, asked of programs.

use axle_hir_core::naming::OWN_TEMP_PREFIX;

use crate::tests;

/// `swap` puts another object in the field, `peek` only reads. Each function loops, so
/// no inliner takes the call away.
const PROGRAM: &str = "class Leaf { pub v : i64; Leaf(v : i64) { self.v = v; } }
class Node {
    pub v : i64; pub leaf : Leaf; pub name : string;
    Node(v : i64) { self.v = v; self.leaf = new Leaf(v); self.name = \"n\"; }
    pub fn read(self) : i64 { return turns(self.v); }
    pub fn rename(mut self, v : i64) : i64 { self.v = turns(v); self.name = \"m${v}\"; return v; }
    pub fn cut(self, mut h : Holder) : i64 { swap(mut h); return self.v; }
}
class Holder {
    pub node : Shared<Node>; pub maybe : Shared<Node> | null; pub many : Shared<Node>[]; pub plain : Node;
    Holder() { self.node = share new Node(1); self.maybe = null; self.many = new Shared<Node>[2]; self.plain = new Node(3); }
}
class Built { pub v : i64; Built(n : Shared<Node>) { self.v = turns(n.v); } }
class Breaker { pub v : i64; Breaker(mut h : Holder, n : Shared<Node>) { swap(mut h); self.v = n.v; } }
trait Reads { fn take(self, n : Shared<Node>) : i64; }
fn turns(n : i64) : i64 { var k : i64 = 0; while (k < n) { k = k + 1; } return k; }
fn swap(mut h : Holder) : void { h.node = share new Node(turns(2)); }
fn swapped(mut h : Holder) : i64 { swap(mut h); return 0; }
fn peek(n : Shared<Node>) : i64 { return turns(n.v); }
fn peek_with(n : Shared<Node>, k : i64) : i64 { return turns(n.v + k); }
fn peek_maybe(mut h : Holder, n : Shared<Node> | null) : i64 { swap(mut h); return n?.v ?? 0; }
fn cleared(mut h : Holder, n : Shared<Node> | null) : i64 { h.maybe = null; return n?.v ?? turns(2); }
fn replace(mut h : Holder, n : Shared<Node>) : i64 { swap(mut h); return n.v; }
fn replace_leaf(mut h : Holder, l : Leaf) : i64 { swap(mut h); return l.v; }
fn replace_plain(mut h : Holder, n : Node) : i64 { swap(mut h); return n.v; }
fn look(n : Node) : i64 { return turns(n.v); }
fn made() : Shared<Node> { return share new Node(turns(5)); }
fn count(mut h : Holder, n : i64) : i64 { swap(mut h); return n; }
";

/// How many temporaries the pass gave `caller(h, reads)`, whose body is `body`. `h` is
/// `mut` only for a body that changes it: the other way round is refused.
fn names_in(body: &str) -> usize {
    let holder = match body.contains("mut h") {
        true => "mut h",
        false => "h",
    };
    let source =
        format!("{PROGRAM}fn caller({holder} : Holder, reads : Reads) : i64 {{ {body} }}\n");
    let program = tests::analyze_code_uninlined(&source);
    tests::user_fn(&program, "caller")
        .locals
        .iter()
        .filter(|local| local.name.starts_with(OWN_TEMP_PREFIX))
        .count()
}

#[track_caller]
fn assert_held(body: &str) {
    assert_eq!(names_in(body), 1, "one handle has to be held: {body}");
}

#[track_caller]
fn assert_lent_as_it_is(body: &str) {
    assert_eq!(names_in(body), 0, "nothing has to be held: {body}");
}

#[test]
fn test_held_handles_names_the_field_the_callee_may_store_over() {
    assert_held("return replace(mut h, h.node);");
    assert_held("return replace(mut h, h.many[1]);");
    assert_held("return peek_maybe(mut h, h.maybe);");
    assert_held("return cleared(mut h, h.maybe);");
}

#[test]
fn test_held_handles_names_the_handle_under_what_is_read_through_it() {
    assert_held("return replace_leaf(mut h, h.node.leaf);");
    assert_held("return h.node.cut(mut h);");
}

/// `*handle` lends the object with no count, so the handle is held as it is when it is
/// passed itself. An unnamed one is given a name, to be released under.
#[test]
fn test_held_handles_names_the_handle_under_the_object_it_lends() {
    assert_held("return replace_plain(mut h, *h.node);");
    assert_held("return replace_plain(mut h, *h.many[1]);");
    assert_held("return look(*made());");
    assert_held("return h.plain.v > 1 ? look(*made()) : 0;");
}

#[test]
fn test_held_handles_leaves_the_handle_of_an_object_nothing_releases() {
    assert_lent_as_it_is("return look(*h.node);");
    assert_lent_as_it_is("let n = h.node; return replace_plain(mut h, *n);");
}

/// The callee stores into nothing, or a number and a text into the object itself: the
/// field keeps its count for the whole call, so none is taken.
#[test]
fn test_held_handles_leaves_a_field_the_callee_cannot_release() {
    assert_lent_as_it_is("return peek(h.node);");
    assert_lent_as_it_is("return h.node.read();");
    assert_lent_as_it_is("return peek(h.many[0]);");
    assert_lent_as_it_is("swap(mut h); return h.node.rename(4);");
}

/// A name already took a count of its own.
#[test]
fn test_held_handles_leaves_a_handle_a_name_holds() {
    assert_lent_as_it_is("let n = h.node; return replace(mut h, n);");
    assert_lent_as_it_is("let n = h.node; return replace_leaf(mut h, n.leaf);");
}

/// A number is copied before the call, and a plain object has no count to take.
#[test]
fn test_held_handles_leaves_a_number_and_a_plain_object() {
    assert_lent_as_it_is("return count(mut h, h.node.v);");
    assert_lent_as_it_is("return replace_plain(mut h, h.plain);");
}

/// `peek_with` only reads. What is evaluated between the read of the field and the call
/// releases it all the same; what is evaluated before the read does not.
#[test]
fn test_held_handles_counts_the_operands_evaluated_after() {
    assert_held("return peek_with(h.node, swapped(mut h));");
    assert_lent_as_it_is("return peek_with(h.node, h.node.read());");
    assert_lent_as_it_is("return swapped(mut h) + peek(h.node);");
}

/// Only a constructor that touches another object may release one.
#[test]
fn test_held_handles_tells_what_a_constructor_does_to_others() {
    assert_lent_as_it_is("let b = new Built(h.node); return b.v;");
    assert_held("let b = new Breaker(mut h, h.node); return b.v;");
}

/// Nobody can say which body runs.
#[test]
fn test_held_handles_holds_for_a_body_it_cannot_name() {
    assert_held("return reads.take(h.node);");
}

/// The condition runs at each turn, and only one side of a choice runs.
#[test]
fn test_held_handles_follows_a_call_that_runs_on_each_turn_or_on_one_path() {
    assert_held("var k : i64 = 0; while (replace(mut h, h.node) < k) { k += 1; } return k;");
    assert_held("return h.plain.v > 1 ? replace(mut h, h.node) : 0;");
}

/// A callee that stores over no holder releases nothing the caller reads through.
#[test]
fn test_held_handles_a_read_no_callee_releases_is_lent() {
    assert_lent_as_it_is("return peek(h.node);");
    assert_lent_as_it_is("return peek_with(h.node, 3);");
    assert_lent_as_it_is("return peek(h.many[1]);");
    assert_held("return replace(mut h, h.node);");
}
