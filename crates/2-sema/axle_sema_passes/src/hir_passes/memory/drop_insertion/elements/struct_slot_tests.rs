//! A struct in a slot of an array held by a field: a store into the slot, or over the
//! whole array, releases what the displaced struct holds, unless something may still read
//! it.

use axle_hir::stmt::HirStmtKind;

use crate::tests::{self, FreeArrays};

const SHELF: &str = "class Tag { pub code : i32; Tag(code : i32) { self.code = code; } }
struct Row { numbers : i32[]; name : i32; tag : Tag; }
class Shelf {
    pub rows : Row[];
    Shelf() { self.rows = new Row[2]; }
}
fn row(n : i32) : Row { return Row { numbers: new i32[n], name: n, tag: new Tag(n) }; }
fn nameOf(rows : Row[]) : i32 { return rows[0].name; }
fn firstOf(one : Row) : i32 { return one.numbers[0]; }
";

/// What `replace` releases when it runs `store`, beside a function that runs `body`.
struct Released {
    /// The slots it empties.
    slots: usize,
    /// The arrays it frees with what their slots hold.
    arrays: usize,
}

impl Released {
    fn by(store: &str, body: &str) -> Self {
        let program = tests::analyze_code_uninlined(&format!(
            "{SHELF}fn replace(mut s : Shelf, i : i32) : i32 {{ {store} return 0; }}
fn job(mut s : Shelf, other : Shelf, c : bool) : i32 {{ {body} }}
fn main() : i32 {{ return 0; }}"
        ));
        Self {
            slots: tests::count_stmts(&program, "replace", |kind| {
                matches!(kind, HirStmtKind::ReclaimSlot { .. })
            }),
            arrays: FreeArrays::of(&program, "replace").walking,
        }
    }
}

const SLOT_STORE: &str = "s.rows[0] = Row { numbers: new i32[4], name: 1, tag: new Tag(1) };";
const ARRAY_STORE: &str = "s.rows = new Row[3];";
const QUIET: &str = "s.rows[1].name = 4; return 0;";

#[test]
fn test_struct_slot_overwritten_by_a_new_struct_is_released() {
    let stores = [
        SLOT_STORE,
        "s.rows[i] = Row { numbers: new i32[4], name: 1, tag: new Tag(1) };",
        "s.rows[i % 2] = Row { numbers: [1, 2, 3], name: 1, tag: new Tag(1) };",
        "s.rows[0] = row(5);",
        "if (i > 0) { s.rows[0] = row(5); }",
        "for (k of 0..i) { s.rows[0] = row(k); }",
    ];
    for store in stores {
        assert_eq!(Released::by(store, QUIET).slots, 1, "{store}");
    }
}

/// An index that may answer something else the second time names no slot to release.
#[test]
fn test_struct_slot_under_an_index_read_once_is_left() {
    let store = "s.rows[nameOf(s.rows)] = row(5);";
    assert_eq!(Released::by(store, QUIET).slots, 0);
}

#[test]
fn test_struct_array_replaced_whole_is_released_with_its_slots() {
    for store in [ARRAY_STORE, "s.rows = [row(1), row(2)];"] {
        assert_eq!(Released::by(store, QUIET).arrays, 1, "{store}");
    }
}

/// What a read takes away is a number, or is over before the function that replaces runs.
#[test]
fn test_struct_slot_read_in_place_keeps_the_release() {
    let bodies = [
        "return s.rows[0].name + replace(mut s, 1);",
        "return s.rows[0].numbers[1] + replace(mut s, 1);",
        "s.rows[1].name = 4; return replace(mut s, 1);",
        "s.rows[1].numbers[0] = 4; return replace(mut s, 1);",
        "return s.rows[0].tag.code + replace(mut s, 1);",
        "return nameOf(s.rows) + replace(mut s, 1);",
        "return s.rows.length as i32 + replace(mut s, 1);",
    ];
    for body in bodies {
        assert_eq!(Released::by(SLOT_STORE, body).slots, 1, "{body}");
        assert_eq!(Released::by(ARRAY_STORE, body).arrays, 1, "{body}");
    }
}

/// The array a struct holds is read after the struct was replaced.
#[test]
fn test_struct_slot_whose_array_is_read_after_the_store_is_left() {
    let bodies = [
        "let n = s.rows[0].numbers; replace(mut s, 1); return n[0];",
        "var n = s.rows[0].numbers; if (c) { n = s.rows[1].numbers; } replace(mut s, 1); return n[0];",
        "let n = c ? s.rows[0].numbers : other.rows[0].numbers; replace(mut s, 1); return n[0];",
        "let t = s.rows[0].tag; replace(mut s, 1); return t.code;",
        "let all = s.rows; replace(mut s, 1); return all[0].name;",
    ];
    for body in bodies {
        assert_eq!(Released::by(SLOT_STORE, body).slots, 0, "{body}");
        assert_eq!(Released::by(ARRAY_STORE, body).arrays, 0, "{body}");
    }
}
