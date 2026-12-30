//! A name for the object in a slot of a field, off real front-end output: the store into
//! the slot, or over the whole array, releases what it displaces only where no name still
//! leads into it, and only where every array ever stored holds its objects alone.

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

/// A loop names each object in turn, and the array for as long as it runs.
#[test]
fn test_walked_array_no_longer_read_when_replaced_is_released() {
    let bodies = [
        "var s = 0; for (k of h.kids) { s = s + k.v; } return s + replace(mut h);",
        "var s = 0; for (k of h.kids) { s = s + k.cost(); } replace(mut h); return s;",
        "replace(mut h); var s = 0; for (k of h.kids) { s = sum(s, k, 1); } return s;",
        "for (k of h.kids) { if (k.v > 1) { return k.v; } } return replace(mut h);",
        "var s = 0; for (a of h.kids) { for (b of h.kids) { s = s + a.v * b.v; } } return s + replace(mut h);",
        "var s = 0; for (k of h.kids) { let p = k.part; if (p.v == 2) { continue; } s = s + p.v; } return s + replace(mut h);",
        "var s = 0; for (k of h.kids) { s = s + k.v; break; } replace(mut h); return s;",
    ];
    for body in bodies {
        assert!(slot_store_releases_beside(body), "{body}");
        assert!(array_store_releases_beside(body), "{body}");
    }
}

/// The next turn reads the array again, so replacing it under the loop frees it too soon.
#[test]
fn test_walked_array_replaced_under_its_loop_is_left_alone() {
    let bodies = [
        "var s = 0; for (k of h.kids) { s = s + k.v; replace(mut h); } return s;",
        "var s = 0; for (k of h.kids) { s = s + k.v; h.kids = new Card[2]; } return s;",
        "for (a of h.kids) { for (b of h.kids) { replace(mut h); } } return 0;",
    ];
    for body in bodies {
        assert!(!array_store_releases_beside(body), "{body}");
    }
}

/// The object is read, or held, past the store that would release it.
#[test]
fn test_walked_array_whose_object_is_still_read_is_left_alone() {
    let bodies = [
        "for (k of h.kids) { let n = replace(mut h); return k.v + n; } return 0;",
        "for (k of h.kids) { let q = k; replace(mut h); return q.v; } return 0;",
        "for (k of h.kids) { return readLate(k, mut h); } return 0;",
        "for (k of h.kids) { let p = k.part; replace(mut h); return p.v; } return 0;",
        "var b = new Card[2]; var i = 0; for (k of h.kids) { b[i] = k; i = i + 1; } h.kids = b; return 0;",
        "for (k of c ? h.kids : new Card[1]) { let n = replace(mut h); return k.v + n; } return 0;",
    ];
    for body in bodies {
        assert!(!slot_store_releases_beside(body), "{body}");
        assert!(!array_store_releases_beside(body), "{body}");
    }
}

/// Whether `h.kids = <second>` releases the cards of an array that is `<first>`.
fn replacing_releases(first: &str, second: &str) -> bool {
    let program = tests::analyze_code_uninlined(&format!(
        "class Card {{ pub v : i32; Card(v : i32) {{ self.v = v; }} }}
fn pair(k : i32) : Card[] {{ let p : Card[] = new Card[2]; p[0] = new Card(k); p[1] = new Card(k + 1); return p; }}
fn made(k : i32) : Card {{ return new Card(k); }}
class Spare {{ pub cards : Card[]; Spare() {{ self.cards = [new Card(9)]; }} }}
fn held(s : Spare) : Card {{ return s.cards[0]; }}
fn listed(k : i32) : Card[] {{ return [new Card(k), new Card(k + 1)]; }}
fn relayed(k : i32) : Card[] {{ return pair(k); }}
fn grown(old : Card[]) : Card[] {{ let p : Card[] = new Card[4]; for (i of 0..old.length) {{ p[i] = old[i]; }} return p; }}
fn same(old : Card[], c : bool) : Card[] {{ if (c) {{ return old; }} return pair(5); }}
class Holder {{ pub kids : Card[]; Holder(c : bool) {{ self.kids = {first}; }} }}
fn replace(mut h : Holder, s : Spare, c : bool) : void {{ h.kids = {second}; }}
fn main() : i32 {{ return 0; }}"
    ));
    FreeArrays::of(&program, "replace").walking == 1
}

/// An array a function filled with objects of its own is as good as one filled in place,
/// whichever of the two the field held first.
#[test]
fn test_replaced_array_a_function_filled_is_released_with_its_objects() {
    let filled = [
        "pair(1)",
        "listed(1)",
        "relayed(1)",
        "c ? pair(1) : listed(3)",
        "c ? relayed(1) : pair(2)",
    ];
    for array in filled {
        assert!(replacing_releases("new Card[2]", array), "{array}");
        assert!(replacing_releases(array, "new Card[2]"), "{array}");
        assert!(replacing_releases(array, array), "{array}");
    }
}

/// The objects of a literal are the field's when each was made for it.
#[test]
fn test_replaced_array_a_literal_filled_is_released_with_its_objects() {
    let filled = [
        "[new Card(1), new Card(2)]",
        "[made(1), new Card(2)]",
        "[made(1), made(2), made(3)]",
        "[c ? made(1) : new Card(2)]",
    ];
    for array in filled {
        assert!(replacing_releases("new Card[2]", array), "{array}");
        assert!(replacing_releases(array, "new Card[2]"), "{array}");
        assert!(replacing_releases(array, array), "{array}");
    }
}

/// One object that is still somebody else's keeps every release back.
#[test]
fn test_replaced_array_a_literal_filled_with_a_held_object_is_left_alone() {
    let held = [
        "[held(s)]",
        "[new Card(1), held(s)]",
        "[c ? new Card(1) : held(s)]",
    ];
    for array in held {
        assert!(!replacing_releases("new Card[2]", array), "{array}");
        assert!(!replacing_releases("[new Card(1)]", array), "{array}");
    }
}

/// A function that hands on what the field already holds keeps every release back.
#[test]
fn test_replaced_array_a_function_filled_from_the_field_is_left_alone() {
    let from_the_field = [
        "grown(h.kids)",
        "same(h.kids, c)",
        "c ? pair(1) : grown(h.kids)",
    ];
    for array in from_the_field {
        assert!(!replacing_releases("new Card[2]", array), "{array}");
        assert!(!replacing_releases("pair(1)", array), "{array}");
    }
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
