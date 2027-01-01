//! A store into the slot of an array of objects, beside what is read or named around
//! it: the object the slot held is released once, and nothing else is.

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use crate::tests;

const CARDS: &str = "class Card { pub v : i32; Card(v : i32) { self.v = v; } }
class Holder { pub kids : Card[]; Holder() { self.kids = new Card[2]; } }
";

const MAIN: &str = "fn main() : i32 { return 0; }\n";

/// How many releases the named function holds: a slot reclaim, an owned object,
/// an array or a struct teardown, counted together.
fn releases_in(function: &str, body: &str) -> usize {
    let program: HirProgram = tests::analyze_code_uninlined(&format!("{CARDS}{body}{MAIN}"));
    tests::count_stmts(&program, function, |kind| {
        matches!(
            kind,
            HirStmtKind::ReclaimSlot { .. }
                | HirStmtKind::DropOwnedObject { .. }
                | HirStmtKind::FreeArray { .. }
                | HirStmtKind::DropArray { .. }
                | HirStmtKind::StackDtor { .. }
        )
    })
}

/// An element read by index and used only in place is not a second name, so
/// the store still displaces its object.
#[test]
fn test_slot_read_in_place_before_the_store_still_releases_the_displaced_object() {
    let read_in_place = "fn readThenStore(mut h : Holder) : i32 {
    let v = h.kids[0].v;
    h.kids[0] = new Card(2);
    return v;
}
";
    assert_eq!(releases_in("readThenStore", read_in_place), 1);
}

/// A slot stored under a branch only releases when the branch is taken, so the
/// store is one statement and the fall-through adds none.
#[test]
fn test_slot_store_under_a_branch_is_one_release_site() {
    let branch = "fn maybe(mut h : Holder, c : bool) : void {
    if (c) { h.kids[1] = new Card(4); }
}
";
    assert_eq!(releases_in("maybe", branch), 1);
}

/// The stored value is a fresh object named by a local that is then read. The
/// local takes the object, and the displaced one is released once.
#[test]
fn test_slot_store_of_a_named_fresh_object_releases_the_displaced_object_once() {
    let named_store = "fn named(mut h : Holder) : i32 {
    let c = new Card(7);
    h.kids[0] = c;
    return 0;
}
";
    assert_eq!(releases_in("named", named_store), 1);
}
