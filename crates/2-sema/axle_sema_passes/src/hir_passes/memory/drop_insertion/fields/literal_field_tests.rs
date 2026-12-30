//! The enum field of a struct only literals write, off real front-end output.
//!
//! The destructor of the struct releases the payload where every literal of the program
//! takes its value over and nothing else names it. One literal that only carries a value
//! refuses the field everywhere: that value's own name releases it.

use axle_hir::stmt::HirStmtKind;

use crate::tests;

const PAIR: &str = "class Node {
    pub v : i32;
    Node(v : i32) { self.v = v; }
}
enum Slot { Empty, Full(Node) }
struct Pair { pub slot : Slot; pub count : i32; }
fn made(v : i32) : Slot { return Slot::Full(new Node(v)); }
fn valueOf(s : Slot) : i32 {
    return match s { Slot::Full(n) => n.v, Slot::Empty => 100 };
}
";

/// Whether the destructor of `Pair` releases its payload, in a program that also holds
/// `user`.
fn the_payload_is_released(user: &str) -> bool {
    let program =
        tests::analyze_code_uninlined(&format!("{PAIR}{user}\nfn main() : i32 {{ return 0; }}"));
    let releases = tests::count_stmts(&program, "Pair::__dtor", |kind| {
        matches!(kind, HirStmtKind::DropEnumPayload { .. })
    });
    releases > 0
}

#[test]
fn test_literal_field_taken_by_every_literal_is_released() {
    let users = [
        "fn job() : i32 { let p = Pair { slot: Slot::Full(new Node(1)), count: 2 }; return p.count; }",
        "fn job() : i32 { let p = Pair { slot: made(1), count: 2 }; return valueOf(p.slot); }",
        "fn job(c : bool) : i32 { let p = Pair { slot: c ? made(1) : Slot::Empty, count: 2 }; return p.count; }",
        "fn job() : Pair { return Pair { slot: made(1), count: 2 }; }",
        "fn job() : i32 {
            let p = Pair { slot: made(1), count: 2 };
            let q = Pair { slot: Slot::Empty, count: 3 };
            return p.count + q.count;
        }",
    ];
    for user in users {
        assert!(the_payload_is_released(user), "{user}");
    }
}

/// Whether `job` runs the destructor of the struct it built, given `returned` as what it
/// answers.
fn the_struct_is_released_by(returned: &str) -> bool {
    let program = tests::analyze_code_uninlined(&format!(
        "{PAIR}fn job() {returned} }}\nfn main() : i32 {{ return 0; }}"
    ));
    let releases = tests::count_stmts(&program, "job", |kind| {
        matches!(kind, HirStmtKind::StackDtor { .. })
    });
    releases > 0
}

/// The destructor may release the payload, so a function that hands the payload to its
/// caller must not run it.
#[test]
fn test_literal_field_returned_withholds_the_release_of_the_struct() {
    assert!(the_struct_is_released_by(
        ": i32 { let p = Pair { slot: made(1), count: 2 }; return p.count;"
    ));
    let handed_back = [
        ": Slot { let p = Pair { slot: made(1), count: 2 }; return p.slot;",
        ": Slot { let p = Pair { slot: made(1), count: 2 }; let s = p.slot; return s;",
    ];
    for job in handed_back {
        assert!(!the_struct_is_released_by(job), "{job}");
    }
}

#[test]
fn test_literal_field_named_elsewhere_is_left_alone() {
    let users = [
        // The value keeps its own name, which releases it.
        "fn job() : i32 {
            let s = made(1);
            let p = Pair { slot: s, count: 2 };
            return valueOf(s) + p.count;
        }",
        // One literal that carries refuses the field for the other too.
        "fn job(s : Slot) : i32 {
            let p = Pair { slot: s, count: 2 };
            let q = Pair { slot: made(1), count: 3 };
            return p.count + q.count;
        }",
    ];
    for user in users {
        assert!(!the_payload_is_released(user), "{user}");
    }
}
