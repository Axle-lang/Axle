//! Arrays that exchange names, off real front-end output: every teardown of a group
//! walks its slots, or none does.

use crate::tests::{self, FreeArrays};

const PRELUDE: &str = "class Node {
    pub v : i32;
    Node(v : i32) { self.v = v; }
    drop() { print(\"d\"); }
}
class Holder {
    nodes : Node[];
    Holder() { self.nodes = pair(7); }
    pub fn lent(self) : Node[] { return self.nodes; }
}
@inline(never)
fn pair(v : i32) : Node[] {
    var made = new Node[2]; made[0] = new Node(v); made[1] = new Node(v + 1); return made;
}
@inline(never)
fn eat(own all : Node[]) : i32 { return all[0].v; }
";

/// The teardowns of the arrays of `job`, which runs `body` after `a` and `d` are made.
fn teardowns_of(body: &str) -> FreeArrays {
    let program = tests::analyze_code_uninlined(&format!(
        "{PRELUDE}fn job(c : bool, h : Holder) : i32 {{ var a = pair(1); var d = pair(3); {body} }}
fn main() : i32 {{ return 0; }}"
    ));
    FreeArrays::of(&program, "job")
}

#[test]
fn test_array_aliases_every_teardown_of_a_proven_group_walks_its_slots() {
    let bodies = [
        "a = d; return a[0].v;",
        "let b = a; a = d; return b[0].v + a[1].v;",
        "let b = a; a = d; d = b; return a[0].v + d[1].v;",
        "let b = a; let k = b; a = d; return k[0].v;",
        "let b = c ? a : d; return b[0].v;",
        "let b = c ? a : (c ? d : a); return b[0].v + d[1].v;",
        "a = c ? d : a; return a[0].v;",
        "for i of 0..2 { let next = pair(i); a = next; } return a[0].v + d[0].v;",
        "a = a; return a[0].v;",
    ];
    for body in bodies {
        let releases = teardowns_of(body);
        assert!(releases.walking > 0, "{body}");
        assert_eq!(releases.bare, 0, "{body}");
    }
}

/// `d` is untouched by the refusal when no store and no choice puts it in the group.
#[test]
fn test_array_aliases_a_refusal_of_one_name_reaches_its_group_and_no_further() {
    let refused = "a[0] = h.lent()[0];";
    let grouped = teardowns_of(&format!("{refused} a = d; return a[0].v;"));
    let apart = teardowns_of(&format!("{refused} return a[0].v + d[0].v;"));
    assert_eq!(grouped.walking, 0);
    assert_eq!((apart.walking, apart.bare), (1, 1));
}

#[test]
fn test_array_aliases_a_choice_that_may_yield_another_buffer_is_refused() {
    let bodies = [
        "let b = c ? a : h.lent(); return b[0].v;",
        "a = c ? h.lent() : a; return a[0].v;",
        "a = h.lent(); return a[0].v;",
    ];
    for body in bodies {
        let releases = teardowns_of(&format!("eat(own d); {body}"));
        assert_eq!(releases.walking, 0, "{body}");
    }
}
