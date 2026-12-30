//! Which `let`s hold the handle their value is read through, asked of programs.

use axle_hir_core::naming::OWN_TEMP_PREFIX;

use crate::tests;

const PROGRAM: &str = "class Leaf { pub v : i64; Leaf(v : i64) { self.v = v; } }
class Node {
    pub v : i64; pub leaf : Leaf; pub leaves : Leaf[];
    Node(v : i64) { self.v = v; self.leaf = new Leaf(v); self.leaves = new Leaf[1]; self.leaves[0] = new Leaf(v); }
}
class Holder {
    pub node : Shared<Node>; pub many : Shared<Node>[]; pub plain : Node; pub count : i64;
    Holder() { self.node = share new Node(1); self.many = new Shared<Node>[2]; self.plain = new Node(3); self.count = 0; }
}
fn turns(n : i64) : i64 { var k : i64 = 0; while (k < n) { k = k + 1; } return k; }
fn swap(mut h : Holder) : void { h.node = share new Node(turns(2)); }
fn tally(mut h : Holder) : void { h.count = turns(2); }
fn made() : Shared<Node> { return share new Node(turns(1)); }
";

/// The temporaries the pass declared in `caller(mut h) : result`, whose body is `body`.
fn names_in(result: &str, body: &str) -> usize {
    let source = format!("{PROGRAM}fn caller(mut h : Holder) : {result} {{ {body} }}\n");
    let program = tests::analyze_code_uninlined(&source);
    tests::user_fn(&program, "caller")
        .locals
        .iter()
        .filter(|local| local.name.starts_with(OWN_TEMP_PREFIX))
        .count()
}

#[track_caller]
fn assert_held(body: &str) {
    assert_eq!(
        names_in("i64", body),
        1,
        "one handle has to be held: {body}"
    );
}

#[track_caller]
fn assert_viewed_as_it_is(body: &str) {
    assert_eq!(names_in("i64", body), 0, "nothing has to be held: {body}");
}

#[test]
fn test_held_views_names_the_handle_of_a_field_or_an_element() {
    assert_held("let l = h.node.leaf; swap(mut h); return l.v;");
    assert_held("let l = h.many[0].leaf; h.many[0] = made(); return l.v;");
    assert_held("let l = h.node.leaves[0]; swap(mut h); return l.v;");
}

/// `s` is a name, and the body gives it another object.
#[test]
fn test_held_views_names_a_local_the_body_stores_over() {
    assert_held("var s = made(); let l = s.leaf; s = made(); swap(mut h); return l.v;");
    assert_viewed_as_it_is("let s = made(); let l = s.leaf; swap(mut h); return l.v;");
}

/// The name is older than the view it is given: the handle waits from the entry on.
#[test]
fn test_held_views_names_the_handle_of_a_view_stored_over_a_name() {
    assert_held("var l = new Leaf(8); l = h.node.leaf; swap(mut h); return l.v;");
    assert_held("let d = new Leaf(8); var l = d; if (h.count > 0) { l = h.node.leaf; } swap(mut h); return l.v;");
    assert_held("var l : Leaf | null = null; for i of 0..3 { l = h.node.leaf; swap(mut h); } return l?.v ?? 0;");
}

/// Each path holds the handle it reads, and the others hold a null.
#[test]
fn test_held_views_names_the_handle_of_each_value_a_choice_may_be() {
    let choices = |body: &str| names_in("i64", body);
    let one =
        "let d = new Leaf(8); let l = h.count > 0 ? h.node.leaf : d; swap(mut h); return l.v;";
    let two = "let l = h.count > 0 ? h.node.leaf : h.many[0].leaf; swap(mut h); return l.v;";
    let stored = "var l = new Leaf(8); l = match h.count { 0 => h.node.leaf, _ => h.many[0].leaf, }; swap(mut h); return l.v;";
    assert_eq!(choices(one), 1);
    assert_eq!(choices(two), 2);
    assert_eq!(choices(stored), 2);
}

/// Nothing the body runs releases an object: no count is taken.
#[test]
fn test_held_views_leaves_a_body_that_releases_nothing() {
    assert_viewed_as_it_is("let l = h.node.leaf; tally(mut h); return l.v;");
}

/// A number is copied, a handle counts for itself, a plain object has no count.
#[test]
fn test_held_views_leaves_what_needs_no_count() {
    assert_viewed_as_it_is("let v = h.node.v; swap(mut h); return v;");
    assert_viewed_as_it_is("let n = h.node; swap(mut h); return n.v;");
    assert_viewed_as_it_is("let l = h.plain.leaf; swap(mut h); return l.v;");
}

/// The caller goes on reading the object and nobody could give its count back, so none
/// is taken for a view nothing takes away.
#[test]
fn test_held_views_leaves_an_intact_view_the_function_hands_out() {
    let bodies = [
        "swap(mut h); let l = h.node.leaf; return l;",
        "swap(mut h); let l = h.node.leaf; let m = l; return m;",
    ];
    for body in bodies {
        assert_eq!(names_in("Leaf", body), 0, "{body}");
    }
}

/// The view is lost before the caller reads it: a count left behind is the lesser harm.
#[test]
fn test_held_views_holds_a_view_lost_before_it_is_handed_out() {
    let bodies = [
        "let l = h.node.leaf; swap(mut h); return l;",
        "let l = h.node.leaf; if (h.count > 9) { swap(mut h); } return l;",
        "let l = h.node.leaf; let m = l; swap(mut h); return m;",
        "let l = h.many[0].leaf; h.many[0] = made(); return l;",
        // The store may release what `m` held, and nothing says that is not the node.
        "let d = new Leaf(8); var m = d; let l = h.node.leaf; if (h.count > 9) { m = l; } return m;",
    ];
    for body in bodies {
        assert_eq!(names_in("Leaf", body), 1, "{body}");
    }
}
