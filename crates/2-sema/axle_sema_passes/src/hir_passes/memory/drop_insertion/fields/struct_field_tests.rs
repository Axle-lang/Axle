//! A struct held in a field is replaced whole, off real front-end output.
//!
//! The struct is laid out in its holder, so releasing the displaced value is
//! releasing each field it owns. The store does it only where every one of them is
//! the single name of what it holds.

use axle_hir::stmt::HirStmtKind;

use crate::tests;

const HOLDER: &str = "class Node { pub v : i32; Node(v : i32) { self.v = v; } }
struct Pack { pub node : Node; pub k : i32; }
struct Deep { pub pack : Pack; }
class Holder {
    pub kept : Pack;
    pub deep : Deep;
    Holder() {
        self.kept = Pack { node: new Node(1), k: 0 };
        self.deep = Deep { pack: Pack { node: new Node(1), k: 0 } };
    }
    pub fn node(self) : Node { return self.kept.node; }
}
fn valueOf(n : Node) : i32 { return n.v; }
fn nodeOf(p : Pack) : Node { return p.node; }
fn replace(mut h : Holder) : void { h.kept = Pack { node: new Node(2), k: 1 }; }
fn replaceDeep(mut h : Holder) : void {
    h.deep = Deep { pack: Pack { node: new Node(2), k: 1 } };
}
";

/// Whether the store of `function` releases the struct it displaces, in a program
/// that also holds `user`.
fn displaced_struct_is_released(function: &str, user: &str) -> bool {
    let source = format!("{HOLDER}{user}\nfn main() : i32 {{ return 0; }}");
    let program = tests::analyze_code_uninlined(&source);
    let releases = tests::count_stmts(&program, function, |kind| {
        matches!(kind, HirStmtKind::StackDtor { .. })
    });
    releases > 0
}

#[test]
fn test_struct_field_replaced_releases_what_the_old_struct_owns() {
    assert!(displaced_struct_is_released("replace", ""));
    assert!(displaced_struct_is_released("replaceDeep", ""));
}

/// Reading the struct's object in place, and lending it, leaves it with one owner.
#[test]
fn test_struct_field_read_in_place_is_still_released() {
    let users = [
        "fn job(mut h : Holder) : i32 { replace(mut h); return h.kept.node.v; }",
        "fn job(mut h : Holder) : i32 { replace(mut h); return valueOf(h.kept.node); }",
        "fn job(h : Holder) : i32 { return valueOf(h.node()); }",
    ];
    for user in users {
        assert!(displaced_struct_is_released("replace", user), "{user}");
    }
}

/// A second name on the struct's object keeps the whole displaced value.
#[test]
fn test_struct_field_whose_object_is_named_elsewhere_is_kept() {
    let users = [
        "fn job(mut h : Holder) : i32 { let n = h.kept.node; replace(mut h); return n.v; }",
        "fn job(mut h : Holder) : i32 { let n = h.node(); replace(mut h); return n.v; }",
        "fn job(mut h : Holder) : i32 { let n = nodeOf(h.kept); replace(mut h); return n.v; }",
    ];
    for user in users {
        assert!(!displaced_struct_is_released("replace", user), "{user}");
    }
}
