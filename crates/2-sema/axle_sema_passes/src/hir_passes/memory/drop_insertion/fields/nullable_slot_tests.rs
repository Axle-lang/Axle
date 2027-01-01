//! A nullable object slot (`Card | null`) that is stored over releases the object
//! it displaces, once per store, read off front-end programs.

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use crate::tests;

const SLOTTED: &str = "class Card { pub v : i32; Card(v : i32) { self.v = v; } }
class Slotted { pub held : Card | null; Slotted() { self.held = null; } }
";

const MAIN: &str = "fn main() : i32 { return 0; }\n";

/// How many object releases (`DropOwnedObject`) the named function holds.
fn owned_releases_in(function: &str, body: &str) -> usize {
    let program: HirProgram = tests::analyze_code_uninlined(&format!("{SLOTTED}{body}{MAIN}"));
    tests::count_stmts(&program, function, |kind| {
        matches!(kind, HirStmtKind::DropOwnedObject { .. })
    })
}

/// Two stores into the nullable slot release the first object on the second store
/// and the second object at the scope end: two releases. One store is one.
#[test]
fn test_nullable_slot_store_releases_each_displaced_object() {
    let two_stores = "fn twoStores(mut s : Slotted) : i32 {
    s.held = new Card(1);
    s.held = new Card(2);
    return 0;
}
";
    let one_store = "fn oneStore(mut s : Slotted) : i32 {
    s.held = new Card(1);
    return 0;
}
";
    assert_eq!(owned_releases_in("twoStores", two_stores), 2);
    assert_eq!(owned_releases_in("oneStore", one_store), 1);
}
