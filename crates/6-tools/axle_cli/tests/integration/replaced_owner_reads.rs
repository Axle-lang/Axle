//! A value read out of an object is still there after a store replaces the object.
//!
//! `let n = h.head.next; h.head = new Node(2);` displaces the object `n` lies in. The
//! store may release what it displaces, and `next` with it, only when nothing read
//! out of that object can still be named. Each case keeps such a value across the
//! store, fills the freed blocks, then reads it: a node released under its name
//! answers with another number.
//!
//! The release is refused for a field of the whole program, so one such read protects
//! every other: each case is a program of its own.
//!
//! The displaced object is kept, which is a leak: these programs are held to their
//! answers and not to their balance.

use axle_codegen::OptLevel;

use super::alloc_stats::{build_source_and_run_at, AllocCounter};

const PRELUDE: &str = r#"
class Node {
    pub v : i32;
    pub next : Node | null;
    pub marks : i32[];
    pub kids : Node[];

    Node(v : i32) {
        self.v = v;
        self.next = null;
        self.marks = new i32[2 as i64];
        self.marks[0] = v;
        self.kids = new Node[1 as i64];
    }

    drop() { self.v = -7; }

    pub fn after(self) : Node | null { return self.next; }

    pub fn markAfter(self, mut h : Holder) : i32 {
        replace(mut h);
        return self.marks[0];
    }
}

/// A node numbered 1 that holds the number 5 everywhere below it.
fn family() : Node {
    let head = new Node(1);
    head.next = new Node(5);
    head.kids[0] = new Node(5);
    head.marks[0] = 5;
    return head;
}

class Holder {
    pub head : Node;

    Holder() { self.head = family(); }

    pub fn first(self) : Node { return self.head; }

    pub fn second(self) : Node | null { return self.head.next; }
}

fn valueOf(n : Node | null) : i32 { return n?.v ?? 0; }

fn afterOf(n : Node) : Node | null { return n.next; }

/// Takes back the blocks a release left, so that a dangling read is seen.
fn churn() : i32 {
    var t = 0;
    for i of 0..20 {
        let z = new Node(40 + i);
        t = t + z.v;
    }
    return t;
}

fn replace(mut h : Holder) : void {
    h.head = new Node(2);
    churn();
}

fn readAfter(n : Node | null, mut h : Holder) : i32 {
    replace(mut h);
    return valueOf(n);
}
"#;

/// The number every live node below the replaced one holds.
const KEPT: i32 = 5;

/// A program whose one read across a store is `body` exits with [`KEPT`].
fn assert_kept(tag: &str, body: &str) {
    assert_kept_beside(tag, "", body);
}

/// [`assert_kept`] for a `body` that calls `declarations`, which no other case holds.
fn assert_kept_beside(tag: &str, declarations: &str, body: &str) {
    let source = format!("{PRELUDE}{declarations}\nfn main() : i32 {{\n{body}\n}}\n");
    for level in [OptLevel::O0, OptLevel::O2] {
        let (code, stderr) = build_source_and_run_at(
            &source,
            AllocCounter::Uncounted,
            &format!("replaced_owner_{tag}"),
            level,
        );
        assert_eq!(code, Some(KEPT), "{tag} at {level:?}\n{stderr}");
    }
}

#[test]
fn test_read_of_a_field_of_the_replaced_object_stays_valid() {
    assert_kept(
        "field",
        "
            var h = new Holder();
            let n = h.head.next;
            replace(mut h);
            return valueOf(n);
        ",
    );
}

#[test]
fn test_read_of_an_array_of_the_replaced_object_stays_valid() {
    assert_kept(
        "buffer",
        "
            var h = new Holder();
            let marks = h.head.marks;
            replace(mut h);
            return marks[0];
        ",
    );
}

#[test]
fn test_read_of_an_element_of_the_replaced_object_stays_valid() {
    assert_kept(
        "slot",
        "
            var h = new Holder();
            let n = h.head.kids[0];
            replace(mut h);
            return n.v;
        ",
    );
}

#[test]
fn test_read_of_a_field_under_a_shared_holder_stays_valid() {
    assert_kept(
        "shared",
        "
            let h = share new Holder();
            let n = h.head.next;
            h.head = new Node(3);
            churn();
            return valueOf(n);
        ",
    );
}

#[test]
fn test_read_of_what_an_accessor_of_the_holder_returned_stays_valid() {
    assert_kept(
        "accessor",
        "
            var h = new Holder();
            let n = h.second();
            replace(mut h);
            return valueOf(n);
        ",
    );
}

/// How the function that hands a node out is lent the holder.
#[derive(Clone, Copy)]
enum Lent {
    ToRead,
    ToChange,
}

impl Lent {
    fn keyword(self) -> &'static str {
        match self {
            Lent::ToRead => "",
            Lent::ToChange => "mut ",
        }
    }
}

/// A holder that counts its node, and what `taken` gives back out of it or of a node of
/// its own.
fn assert_handed_out_kept(tag: &str, lent: Lent, taken: &str) {
    let lent = lent.keyword();
    let declarations = format!(
        "
class Counter {{
    pub node : Shared<Node>;
    Counter() {{ self.node = share family(); }}
}}

fn taken({lent}c : Counter, again : bool) : Node | null {{
    {taken}
}}
"
    );
    let read_after = format!(
        "
            var c = new Counter();
            let n = taken({lent}c, true);
            churn();
            return valueOf(n);
        "
    );
    assert_kept_beside(tag, &declarations, &read_after);
}

/// The function made the handle, and its exit gives the only count back.
#[test]
fn test_read_of_what_a_function_took_out_of_its_own_handle_stays_valid() {
    let own = "let s = share family();";
    let cases = [
        ("own_handle", "let n = s.next; return n;"),
        ("own_handle_slot", "let n = s.kids[0]; return n;"),
        (
            "own_handle_copy",
            "let n = s.next; let same = n; return same;",
        ),
        (
            "own_handle_second_count",
            "let t = s; let n = t.next; return n;",
        ),
        (
            "own_handle_older",
            "var n : Node | null = null; if (again) { n = s.next; } return n;",
        ),
        (
            "own_handle_chosen",
            "let n = again ? s.kids[0] : new Node(9); return n;",
        ),
        ("own_handle_accessor", "let n = s.after(); return n;"),
    ];
    for (tag, taken) in cases {
        assert_handed_out_kept(tag, Lent::ToRead, &format!("{own} {taken}"));
    }
}

/// The count of `c.node` is what kept `n` alive, and the store gives it back before
/// the caller reads.
#[test]
fn test_read_of_what_a_function_took_out_of_a_replaced_handle_stays_valid() {
    let replaced = "c.node = share new Node(2);";
    let cases = [
        ("handed_out", "let n = c.node.next; REPLACE return n;"),
        (
            "handed_out_slot",
            "let n = c.node.kids[0]; REPLACE return n;",
        ),
        (
            "handed_out_copy",
            "let n = c.node.next; let same = n; REPLACE return same;",
        ),
        (
            "handed_out_branch",
            "let n = c.node.next; if (again) { REPLACE } return n;",
        ),
    ];
    for (tag, taken) in cases {
        assert_handed_out_kept(tag, Lent::ToChange, &taken.replace("REPLACE", replaced));
    }
}

/// The name is given its value on a path or on a turn, and its handle with it.
#[test]
fn test_read_of_what_a_function_gave_to_an_older_name_stays_valid() {
    let replaced = "c.node = share new Node(2);";
    let cases = [
        (
            "handed_out_older",
            "var n : Node | null = null; if (again) { n = c.node.next; } REPLACE return n;",
        ),
        (
            "handed_out_turn",
            "var n : Node | null = null; for k of 0..1 { n = c.node.next; REPLACE } return n;",
        ),
        (
            "handed_out_chosen",
            "let n = again ? c.node.kids[0] : new Node(9); REPLACE return n;",
        ),
    ];
    for (tag, taken) in cases {
        assert_handed_out_kept(tag, Lent::ToChange, &taken.replace("REPLACE", replaced));
    }
}

#[test]
fn test_read_of_what_a_method_of_the_object_returned_stays_valid() {
    assert_kept(
        "method",
        "
            var h = new Holder();
            let n = h.head.after();
            replace(mut h);
            return valueOf(n);
        ",
    );
}

#[test]
fn test_read_of_what_a_function_given_the_object_returned_stays_valid() {
    assert_kept(
        "function",
        "
            var h = new Holder();
            let n = afterOf(h.head);
            replace(mut h);
            return valueOf(n);
        ",
    );
}

#[test]
fn test_read_of_a_field_of_a_replaced_variable_stays_valid() {
    assert_kept(
        "variable",
        "
            var h = family();
            let n = h.next;
            h = new Node(2);
            churn();
            return valueOf(n) + h.v - 2;
        ",
    );
}

#[test]
fn test_read_of_an_array_of_a_replaced_variable_stays_valid() {
    assert_kept(
        "variable_buffer",
        "
            var h = family();
            let marks = h.marks;
            h = new Node(2);
            churn();
            return marks[0] + h.v - 2;
        ",
    );
}

#[test]
fn test_read_of_an_element_of_a_replaced_variable_stays_valid() {
    assert_kept(
        "variable_slot",
        "
            var h = family();
            let n = h.kids[0];
            h = new Node(2);
            churn();
            return n.v + h.v - 2;
        ",
    );
}

#[test]
fn test_read_of_an_object_array_of_a_replaced_variable_stays_valid() {
    assert_kept(
        "variable_array",
        "
            var h = family();
            let kids = h.kids;
            h = new Node(2);
            churn();
            return kids[0].v + h.v - 2;
        ",
    );
}

#[test]
fn test_read_of_an_argument_whose_holder_the_callee_replaces_stays_valid() {
    assert_kept(
        "argument",
        "
            var h = new Holder();
            return readAfter(h.head.next, mut h);
        ",
    );
}

/// The argument is what a method handed back, whose own call names no field.
#[test]
fn test_read_of_an_argument_an_accessor_returned_stays_valid() {
    assert_kept(
        "accessor_argument",
        "
            var h = new Holder();
            return readAfter(h.second(), mut h);
        ",
    );
}

#[test]
fn test_read_of_an_argument_read_out_of_what_an_accessor_returned_stays_valid() {
    assert_kept(
        "inside_accessor_argument",
        "
            var h = new Holder();
            return readAfter(h.first().next, mut h);
        ",
    );
}

#[test]
fn test_read_of_a_receiver_that_replaces_itself_stays_valid() {
    assert_kept(
        "receiver",
        "
            var h = new Holder();
            return h.head.markAfter(mut h);
        ",
    );
}

#[test]
fn test_read_of_a_field_of_an_element_of_a_replaced_array_stays_valid() {
    assert_kept(
        "element",
        "
            var all = new Node[1 as i64];
            all[0] = family();
            let n = all[0].next;
            all = new Node[1 as i64];
            churn();
            return valueOf(n) + (all.length as i32) - 1;
        ",
    );
}
