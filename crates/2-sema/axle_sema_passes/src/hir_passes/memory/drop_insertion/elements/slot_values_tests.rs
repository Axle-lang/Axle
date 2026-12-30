//! What a slot takes over, off real front-end output: an array whose every slot is the
//! only holder of its object runs a teardown that walks the slots.

use axle_hir::stmt::HirStmtKind;

use crate::tests::{self, FreeArrays};

const NODE: &str = "class Node {
    pub v : i32;
    Node(v : i32) { self.v = v; }
    drop() { print(\"d\"); }
}
struct Pair { left : Node; right : Node; }
class Holder {
    pub node : Node;
    Holder() { self.node = new Node(3); }
    pub fn lent(self) : Node { return self.node; }
}
@inline(never)
fn made(v : i32) : Node { return new Node(v); }
";

/// The teardown of the one array of `job`, which runs `body`.
fn teardown_of(body: &str) -> FreeArrays {
    let program = tests::analyze_code_uninlined(&format!(
        "{NODE}fn job(c : bool, own given : Node, h : Holder) : i32 {{ {body} }}\nfn main() : i32 {{ return 0; }}"
    ));
    FreeArrays::of(&program, "job")
}

#[test]
fn test_slot_values_an_object_nobody_else_holds_is_taken_over() {
    let bodies = [
        "let a = new Node[1]; a[0] = c ? new Node(1) : new Node(2); return a[0].v;",
        "let a = new Node[1]; a[0] = c ? new Node(1) : made(2); return a[0].v;",
        "let a = new Node[1]; a[0] = match h.lent().v { 1 => made(1), 2 => new Node(2), _ => new Node(3) }; return a[0].v;",
        "let a = new Node[1]; let t = new Node(5); a[0] = c ? t : new Node(6); return a[0].v;",
        "let a = new Node[1]; let t = new Node(5); let u = new Node(6); a[0] = c ? t : u; return a[0].v;",
        "let a = new Node[1]; a[0] = given; return a[0].v;",
        "let a : Node[] = [c ? new Node(7) : new Node(8), new Node(9)]; return a[0].v;",
        "let a : Node[] = [made(1), made(2)]; return a[0].v;",
        "let a : Node[] = [given, made(2)]; return a[0].v;",
        "let a = new Node[1]; let t = new Node(5); a[0] = c ? t : (h.lent().v == 1 ? t : made(6)); return a[0].v;",
        "let a = new Pair[1]; a[0] = Pair { left: c ? new Node(1) : made(2), right: made(3) }; return a[0].left.v;",
    ];
    for body in bodies {
        let arrays = teardown_of(body);
        assert_eq!((arrays.walking, arrays.bare), (1, 0), "{body}");
    }
}

#[test]
fn test_slot_values_an_object_somebody_else_holds_is_left_alone() {
    let bodies = [
        "let a = new Node[1]; a[0] = c ? h.lent() : new Node(2); return a[0].v;",
        "let a = new Node[1]; a[0] = c ? new Node(1) : (c ? made(2) : h.lent()); return a[0].v;",
        "let a : Node[] = [c ? new Node(7) : h.lent(), new Node(9)]; return a[0].v;",
        "let a = new Pair[1]; a[0] = Pair { left: h.lent(), right: new Node(2) }; return a[0].left.v;",
        // A field of a struct literal carries the parameter.
        "let a = new Pair[1]; a[0] = Pair { left: made(1), right: given }; return a[0].left.v;",
        // Each turn may put the same object in one more slot.
        "let a = new Node[2]; let t = new Node(5); for i of 0..2 { a[i] = c ? t : new Node(i); } return a[0].v;",
    ];
    for body in bodies {
        assert_eq!(teardown_of(body).walking, 0, "{body}");
    }
}

/// How many slots `job` releases one by one, running `body` over arrays its frame
/// holds.
fn slots_released(body: &str) -> usize {
    let program = tests::analyze_code_uninlined(&format!(
        "{NODE}fn job(c : bool, own given : Node, h : Holder) : i32 {{ {body} }}\nfn main() : i32 {{ return 0; }}"
    ));
    tests::count_stmts(&program, "job", |kind| {
        matches!(kind, HirStmtKind::ReclaimSlot { .. })
    })
}

#[test]
fn test_slot_values_each_slot_of_a_frame_array_is_released() {
    let bodies = [
        "let a = [new Node(7), new Node(9)]; return a[0].v;",
        "let a = [c ? new Node(7) : made(8), given]; return a[0].v;",
        "let a = [share new Node(7), share new Node(9)]; return a[0].v;",
        "let a = [new i32[3], new i32[4]]; return a[0][1];",
        "let a = [Pair { left: made(1), right: made(2) }, Pair { left: made(3), right: made(4) }]; return a[0].left.v;",
        // A copy names the same objects, which the first name releases.
        "let a = [new Node(7), new Node(9)]; let b = a; return b[0].v + a[1].v;",
        "let a = [new Node(7), new Node(9)]; let b = c ? a : a; return b[0].v;",
        "let a = [new Node(7), new Node(9)]; let e = a[0]; return e.v + a[1].v;",
    ];
    for body in bodies {
        assert_eq!(slots_released(body), 2, "{body}");
    }
}

#[test]
fn test_slot_values_a_frame_array_beside_another_owner_is_left_alone() {
    let bodies = [
        "let a = [h.lent(), new Node(9)]; return a[0].v;",
        "let t = new Node(3); let a = [t, t]; return a[0].v;",
        "let a = [1, 2]; return a[0];",
        // The object is emptied out of the copy and still named by the array.
        "let a = [new Node(7), new Node(9)]; let b = a; drop b[1]; return a[0].v;",
        "let a = [new Node(7), new Node(9)]; let b = a; drop a[1]; return b[0].v;",
    ];
    for body in bodies {
        assert_eq!(slots_released(body), 0, "{body}");
    }
}

#[test]
fn test_slot_values_the_rows_of_a_fixed_array_release_their_own_slots() {
    let bodies = [
        ("let g = [[new Node(1), made(2)], [made(3), new Node(4)]]; return g[1][0].v;", 4),
        ("let g = [[[new Node(1)], [new Node(2)]], [[made(3)], [made(4)]]]; return g[1][0][0].v;", 4),
        ("var g = [[new Node(1), made(2)]]; g[0][1] = new Node(5); return g[0][1].v;", 2),
        ("var g = [[new Node(1)], [made(2)]]; g[0] = [new Node(5)]; return g[0][0].v;", 2),
    ];
    for (body, slots) in bodies {
        assert_eq!(slots_released(body), slots, "{body}");
    }
}

#[test]
fn test_slot_values_a_fixed_array_with_a_shared_row_releases_nothing() {
    let bodies = [
        "let g = [[new Node(1), h.lent()], [made(3), new Node(4)]]; return g[1][0].v;",
        "var g = [[new Node(1)], [made(2)]]; g[0][0] = h.lent(); return g[0][0].v;",
        "var g = [[new Node(1)], [made(2)]]; g[0] = g[1]; return g[0][0].v;",
        "var g = [[new Node(1)], [made(2)]]; g[0][0] = g[1][0]; return g[0][0].v;",
        "let r = [new Node(1)]; let g = [r, r]; return g[0][0].v;",
        "let g = [[new Node(1)], [made(2)]]; let k = new Holder(); k.node = g[1][0]; return k.node.v;",
        "let g = [[new Node(1)], [made(2)]]; var r = g[0]; r[0] = new Node(9); return r[0].v;",
    ];
    for body in bodies {
        assert_eq!(slots_released(body), 0, "{body}");
    }
}
