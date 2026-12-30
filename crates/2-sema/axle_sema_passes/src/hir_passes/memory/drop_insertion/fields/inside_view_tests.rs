//! A value read from inside the object a field holds, off real front-end output.
//!
//! Replacing the field releases that object and what it owns, the value read out of
//! it included. So a store releases what it displaces only where nothing read from
//! inside it can still be named.

use axle_hir::stmt::HirStmtKind;

use crate::tests;

const HOLDER: &str = "class Node {
    pub v : i32;
    pub next : Node | null;
    pub marks : i32[];
    pub kids : Node[];
    Node(v : i32) {
        self.v = v;
        self.next = null;
        self.marks = new i32[2 as i64];
        self.kids = new Node[1 as i64];
    }
    pub fn after(self) : Node | null { return self.next; }
    pub fn numberAfter(self, mut h : Holder) : i32 { replace(mut h); return self.marks[0]; }
}
class Holder {
    pub head : Node;
    Holder() { self.head = new Node(1); }
    pub fn second(self) : Node | null { return self.head.next; }
    pub fn first(self) : Node { return self.head; }
}
fn valueOf(n : Node | null) : i32 { return n?.v ?? 0; }
fn afterOf(n : Node) : Node | null { return n.next; }
fn make(v : i32) : Node { return new Node(v); }
fn replace(mut h : Holder) : void { h.head = make(9); }
fn replacedMeanwhile(n : Node | null, mut h : Holder) : i32 { replace(mut h); return valueOf(n); }
";

/// Whether the store of `replace` releases the node it displaces, in a program that
/// also holds `user`.
fn a_replaced_head_is_released(user: &str) -> bool {
    let program =
        tests::analyze_code_uninlined(&format!("{HOLDER}{user}\nfn main() : i32 {{ return 0; }}"));
    let releases = tests::count_stmts(&program, "replace", |kind| {
        matches!(kind, HirStmtKind::DropOwnedObject { .. })
    });
    releases > 0
}

#[test]
fn test_inside_view_absent_releases_the_replaced_object() {
    assert!(a_replaced_head_is_released(""));
}

/// Each `job` keeps a value from inside the head across its replacement.
#[test]
fn test_inside_view_held_across_the_store_keeps_the_object() {
    let bodies = [
        "let n = h.head.next; replace(mut h); return valueOf(n);",
        "let n = h.head.next; h.head = make(2); return valueOf(n);",
        "let n = h.head.marks; replace(mut h); return n[0];",
        "let n = h.head.kids[0]; replace(mut h); return n.v;",
        "let n = h.head.next?.next; replace(mut h); return valueOf(n);",
        "let p = h.head; let n = p.kids[0]; replace(mut h); return n.v;",
        "let p = h.head; var s = 0; for n of p.kids { replace(mut h); s = s + n.v; } return s;",
        "let n = h.second(); replace(mut h); return valueOf(n);",
        "let n = h.head.after(); replace(mut h); return valueOf(n);",
        "let n = afterOf(h.head); replace(mut h); return valueOf(n);",
        "let n = h.first().next; replace(mut h); return valueOf(n);",
        "let n = c ? h.head.next : h.second(); replace(mut h); return valueOf(n);",
        "var n : Node | null = null; n = h.head.next; replace(mut h); return valueOf(n);",
        "var s = 0; for m of h.head.marks { replace(mut h); s = s + m; } return s;",
        "return replacedMeanwhile(h.head.next, mut h);",
        "return replacedMeanwhile(h.first(), mut h);",
        "return replacedMeanwhile(h.second(), mut h);",
        "return replacedMeanwhile(c ? h.first() : make(3), mut h);",
        "return replacedMeanwhile(h.first().next, mut h);",
        "return replacedMeanwhile(h.head, mut h);",
        "return h.head.numberAfter(mut h);",
    ];
    for body in bodies {
        let job = format!("fn job(mut h : Holder, c : bool) : i32 {{ {body} }}");
        assert!(!a_replaced_head_is_released(&job), "{body}");
    }
}

/// A number is copied out, and a view that no store can meet is harmless.
#[test]
fn test_inside_view_that_meets_no_store_releases_the_replaced_object() {
    let bodies = [
        "let v = h.head.v; replace(mut h); return v;",
        "let v = h.head.marks[0]; replace(mut h); return v;",
        "replace(mut h); return h.head.next?.v ?? 0;",
        "let n = h.head.marks; return n[0];",
        "return valueOf(h.head.next) + valueOf(h.head);",
    ];
    for body in bodies {
        let holder = match body.contains("mut h") {
            true => "mut h : Holder",
            false => "h : Holder",
        };
        let job = format!("fn job({holder}) : i32 {{ {body} }}");
        assert!(a_replaced_head_is_released(&job), "{body}");
    }
}

/// How many objects `job` releases itself, the ones its stores displace included.
fn objects_released_by(body: &str) -> usize {
    let source =
        format!("{HOLDER}fn job() : i32 {{ {body} }}\nfn main() : i32 {{ return job(); }}");
    let program = tests::analyze_code_uninlined(&source);
    tests::count_stmts(&program, "job", |kind| {
        matches!(kind, HirStmtKind::DropOwnedObject { .. })
    })
}

/// A variable given another object releases the one it held, and with it whatever
/// was read out of that object: the store gives the release up while such a value
/// has a name.
#[test]
fn test_inside_view_of_a_replaced_variable_keeps_the_object() {
    let replaced = "h = make(2); return";
    let nothing_read = objects_released_by(&format!("var h = make(1); {replaced} h.v;"));
    let reads = [
        ("let n = h.next;", "valueOf(n) + h.v"),
        ("let n = h.marks;", "n[0] + h.v"),
        ("let n = h.kids[0];", "n.v + h.v"),
        ("let n = h.kids;", "n[0].v + h.v"),
        ("let n = h.after();", "valueOf(n) + h.v"),
        ("let n = h.next?.next;", "valueOf(n) + h.v"),
        ("var n = h.next; n = h.next?.next;", "valueOf(n) + h.v"),
    ];
    for (read, result) in reads {
        let released =
            objects_released_by(&format!("var h = make(1); {read} {replaced} {result};"));
        assert!(
            released < nothing_read,
            "{read} {released} of {nothing_read}"
        );
    }
}

/// A number read out of the object is a copy: the store releases as if nothing had
/// been read.
#[test]
fn test_inside_view_that_is_a_number_leaves_the_replaced_variable_released() {
    let nothing_read = objects_released_by("var h = make(1); h = make(2); return h.v;");
    let number_read =
        objects_released_by("var h = make(1); let v = h.marks[0]; h = make(2); return v + h.v;");
    assert_eq!(number_read, nothing_read);
}
