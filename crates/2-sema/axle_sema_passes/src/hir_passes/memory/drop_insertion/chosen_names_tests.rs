//! A name only a branch of a value yields (`a[0] = c ? t : made()`): it leaves by the
//! door of that branch, and stays with its body when another one is taken.
//!
//! Entry: whole programs. Exit: which names carry a drop flag, so that a path that
//! keeps the object releases it.

use super::test_support::flagged_names;
use crate::tests;
use crate::tests::user_fn;

const DECLS: &str = "class Node {
    pub v : i32;
    Node(v : i32) { self.v = v; }
    drop() { print(\"d\"); }
}
class Slot {
    pub n : Node | null;
    Slot() { self.n = null; }
}
enum Held { One(Node), Nothing }
@inline(never)
fn made(v : i32) : Node { return new Node(v); }
fn main() : i32 { return 0; }
";

/// The names of `job(c, k)` that carry a drop flag.
fn flagged_in(body: &str) -> Vec<String> {
    let source = format!("{DECLS}@inline(never)\nfn job(c : bool, k : i32) : i32 {{ {body} }}\n");
    let program = tests::analyze_code_uninlined(&source);
    flagged_names(user_fn(&program, "job"))
}

/// Whichever door the choice stands in, the name one branch yields is flagged.
#[test]
fn test_chosen_name_is_flagged_at_every_kind_of_door() {
    let groups = [
        "let a = new Node[1]; let t = new Node(5); a[0] = c ? t : made(6); return a[0].v;",
        "let h = new Slot(); let t = new Node(5); h.n = c ? t : made(6); return 0;",
        "let h = new Slot(); let t = new Node(5);
         h.n = match k { 1 => t, 2 => made(6), _ => made(7) }; return 0;",
        "let t = new Node(5); let e = Held::One(c ? t : made(6));
         return match e { Held::One(n) => n.v, Held::Nothing => 0 };",
    ];
    for leaves in groups {
        assert_eq!(flagged_in(leaves), ["t"], "{leaves}");
    }
}

/// Two names of one choice part from each other, and so does a name two of its
/// branches yield from the path that builds a new object.
#[test]
fn test_chosen_name_each_name_of_a_nested_choice_is_flagged() {
    let two = "let a = new Node[1]; let t = new Node(5); let u = new Node(6);
               a[0] = c ? t : (k == 1 ? u : made(7)); return a[0].v;";
    assert_eq!(flagged_in(two), ["t", "u"]);
    let twice = "let a = new Node[1]; let t = new Node(5);
                 a[0] = c ? t : (k == 1 ? t : made(7)); return a[0].v;";
    assert_eq!(flagged_in(twice), ["t"]);
}

/// The fallback of a `??` is a branch like another.
#[test]
fn test_chosen_name_the_fallback_of_a_coalesce_is_flagged() {
    let fallback = "let a = new Node[1]; let t = new Node(5);
                    var m : Node | null = null; if (c) { m = made(8); }
                    a[0] = m ?? t; return a[0].v;";
    assert!(flagged_in(fallback).contains(&"t".to_string()));
}

/// A bare name leaves whenever its statement runs: no path parts, so no flag.
#[test]
fn test_chosen_name_a_name_stored_on_every_path_needs_no_flag() {
    let always = "let a = new Node[1]; let t = new Node(5); a[0] = t; return a[0].v;";
    assert!(flagged_in(always).is_empty());
}
