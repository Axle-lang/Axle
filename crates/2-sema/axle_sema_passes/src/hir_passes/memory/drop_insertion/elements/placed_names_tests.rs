//! What an array takes over, off real front-end output: each object has one release.

use axle_hir::stmt::HirStmtKind;

use crate::tests;

const NODE: &str = "class Node {
    pub v : i32;
    Node(v : i32) { self.v = v; }
    drop() { print(\"d\"); }
}
class Holder {
    node : Node;
    Holder() { self.node = new Node(3); }
    pub fn lent(self) : Node { return self.node; }
}
@inline(never)
fn made(v : i32) : Node { return new Node(v); }
";

/// What `job` releases when it runs `body`.
#[derive(Debug, PartialEq)]
struct Releases {
    /// The slots, one release each.
    slots: usize,
    /// The objects a name of the frame releases, whatever ran before.
    names: usize,
    /// The objects a name releases unless its drop flag says a slot has them.
    names_behind_a_flag: usize,
}

/// `if (!moved) { drop(n); }`, a release its drop flag guards.
fn is_guarded_release(kind: &HirStmtKind) -> bool {
    let HirStmtKind::If(guard) = kind else {
        return false;
    };
    let [only] = guard.then_block.stmts.as_slice() else {
        return false;
    };
    matches!(only.kind, HirStmtKind::DropOwnedObject { .. })
}

fn releases_of(body: &str) -> Releases {
    let program = tests::analyze_code_uninlined(&format!(
        "{NODE}fn job(c : bool, h : Holder) : i32 {{ {body} }}\nfn main() : i32 {{ return 0; }}"
    ));
    let by_name = tests::count_stmts(&program, "job", |kind| {
        matches!(kind, HirStmtKind::DropOwnedObject { .. })
    });
    let names_behind_a_flag = tests::count_stmts(&program, "job", is_guarded_release);
    Releases {
        slots: tests::count_stmts(&program, "job", |kind| {
            matches!(kind, HirStmtKind::ReclaimSlot { .. })
        }),
        names: by_name - names_behind_a_flag,
        names_behind_a_flag,
    }
}

#[test]
fn test_placed_names_an_object_in_a_slot_is_released_by_the_array_alone() {
    let bodies = [
        "let n = made(1); let a = [n, made(2)]; return a[0].v;",
        "let n = made(1); let m = made(2); let a = [n, m]; return a[0].v;",
        "let n = made(1); let a = [[n], [made(2)]]; return a[0][0].v;",
        "let n = made(1); let a = [[[n]], [[made(2)]]]; return a[0][0][0].v;",
        "let n = made(1); let a = [c ? n : made(3), made(2)]; return a[0].v;",
        "let n = made(1); var a = [made(4), made(5)]; a = [n, made(2)]; return a[0].v;",
        "var t = 0; for i of 0..2 { let n = made(i); let a = [n, made(2)]; t = t + a[0].v; } return t;",
    ];
    for body in bodies {
        let released = releases_of(body);
        assert_eq!((released.slots, released.names), (2, 0), "{body}");
    }
}

/// A path that never builds the array releases the object itself, behind a flag.
#[test]
fn test_placed_names_a_name_placed_on_one_path_is_released_on_the_other() {
    let bodies = [
        "let n = made(1); if (c) { let a = [n, made(2)]; return a[0].v; } return 5;",
        "let n = made(1); var t = 0; if (c) { let a = [n, made(2)]; t = a[0].v; } return t;",
    ];
    for body in bodies {
        let released = releases_of(body);
        assert_eq!((released.slots, released.names), (2, 0), "{body}");
        assert!(released.names_behind_a_flag > 0, "{body}");
    }
}

/// An array that releases nothing takes nothing over.
#[test]
fn test_placed_names_a_name_in_an_unproven_array_keeps_its_release() {
    let bodies = [
        "let n = made(1); let a = [n, h.lent()]; return a[0].v;",
        "let n = made(1); let a = [[n], [h.lent()]]; return a[0][0].v;",
        "let n = made(1); let a = [n, n]; return a[0].v;",
    ];
    for body in bodies {
        let expected = Releases {
            slots: 0,
            names: 1,
            names_behind_a_flag: 0,
        };
        assert_eq!(releases_of(body), expected, "{body}");
    }
}
