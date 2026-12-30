//! A name for the object in a slot of a field, off real front-end output: the store into
//! the slot, or over the whole array, releases what it displaces only where no name still
//! leads into it.

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use crate::tests::{self, FreeArrays};

const HOLDER: &str = "class Part { pub v : i32; Part(v : i32) { self.v = v; } }
class Card {
    pub v : i32;
    pub part : Part;
    Card(v : i32) { self.v = v; self.part = new Part(v); }
    pub fn cost(self) : i32 { return self.v; }
}
class Holder {
    pub kids : Card[];
    Holder() { self.kids = new Card[2]; }
}
fn sum(a : i32, k : Card, b : i32) : i32 { return a + k.v + b; }
fn readLate(k : Card, mut h : Holder) : i32 { let n = replace(mut h); return k.v + n; }
";

/// The program where `replace` runs `store` and `job` runs `body`.
fn program_of(store: &str, body: &str) -> HirProgram {
    tests::analyze_code_uninlined(&format!(
        "{HOLDER}fn replace(mut h : Holder) : i32 {{ {store} return 0; }}
fn job(mut h : Holder, c : bool) : i32 {{ {body} }}
fn main() : i32 {{ return 0; }}"
    ))
}

/// Whether a store into one slot releases the card it displaces beside `body`.
fn slot_store_releases_beside(body: &str) -> bool {
    let program = program_of("h.kids[0] = new Card(2);", body);
    tests::count_stmts(&program, "replace", |kind| {
        matches!(kind, HirStmtKind::ReclaimSlot { .. })
    }) == 1
}

/// Whether a store over the array releases the cards with it beside `body`.
fn array_store_releases_beside(body: &str) -> bool {
    let program = program_of("h.kids = new Card[2];", body);
    FreeArrays::of(&program, "replace").walking == 1
}

#[test]
fn test_named_slot_no_longer_read_when_replaced_is_released() {
    let bodies = [
        "return replace(mut h);",
        "let k = h.kids[0]; let n = k.cost(); replace(mut h); return n;",
        "let k = h.kids[0]; let n = k.v; replace(mut h); return n;",
        "let k = h.kids[0]; let n = sum(1, k, 2); replace(mut h); return n;",
        "let k = h.kids[0]; let part = k.part; let n = part.v; replace(mut h); return n;",
        "replace(mut h); let k = h.kids[0]; return k.v;",
        "var s = 0; for i of 0..2 { let k = h.kids[i]; s = s + k.v; replace(mut h); } return s;",
    ];
    for body in bodies {
        assert!(slot_store_releases_beside(body), "{body}");
        assert!(array_store_releases_beside(body), "{body}");
    }
}

#[test]
fn test_named_slot_still_read_when_replaced_is_left_alone() {
    let bodies = [
        "let k = h.kids[0]; replace(mut h); return k.v;",
        "let k = h.kids[0]; h.kids[0] = new Card(3); return k.v;",
        "let k = h.kids[0]; h.kids = new Card[1]; return k.v;",
        // The name waits in the arguments while a later one replaces the object.
        "let k = h.kids[0]; return sum(0, k, replace(mut h));",
        "let k = h.kids[0]; return sum(0, c ? k : k, replace(mut h));",
        // The callee replaces it, then reads what it was given.
        "let k = h.kids[0]; return readLate(k, mut h);",
        // Another name leads into it.
        "let k = h.kids[0]; let q = k; replace(mut h); return q.v;",
        "let k = h.kids[0]; let q = k; let r = q; replace(mut h); return r.v;",
        "let k = h.kids[0]; let part = k.part; replace(mut h); return part.v;",
        // The next turn reads it, or the way out.
        "let k = h.kids[0]; var s = 0; for i of 0..2 { s = s + k.v; replace(mut h); } return s;",
        "let k = h.kids[0]; defer sum(0, k, 0); replace(mut h); return 0;",
        // The object moves to another array.
        "var b = new Card[2]; b[0] = h.kids[0]; h.kids = b; return 0;",
        "var b = new Card[2]; for i of 0..2 { let k = h.kids[i]; b[i] = k; } h.kids = b; return 0;",
        "let k = h.kids[0]; let q = k; var b = new Card[2]; b[0] = q; h.kids = b; return 0;",
    ];
    for body in bodies {
        assert!(!slot_store_releases_beside(body), "{body}");
        assert!(!array_store_releases_beside(body), "{body}");
    }
}
