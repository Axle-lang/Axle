//! A store into one slot of an object array releases the object it displaces,
//! and the same store is left alone when that object is named elsewhere.
//!
//! The release is a `ReclaimSlot` statement in the method that makes the store.
//! Each case is a program whose only difference from its twin is the name of the
//! displaced object.

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use crate::tests;

const CARDS: &str = "class Card { pub v : i32; Card(v : i32) { self.v = v; } }
class Holder {
    pub kids : Card[];
    Holder() { self.kids = new Card[2]; }
    pub fn first(self) : i32 { return self.kids[0].v; }
}
";

const MAIN: &str = "fn main() : i32 { return 0; }\n";

/// How many slot reclaims (`ReclaimSlot`) the named function holds, in a program
/// made of the holder and `user`.
fn slot_reclaims_in(function: &str, user: &str) -> usize {
    let program: HirProgram = tests::analyze_code_uninlined(&format!("{CARDS}{user}{MAIN}"));
    tests::count_stmts(&program, function, |kind| {
        matches!(kind, HirStmtKind::ReclaimSlot { .. })
    })
}

#[test]
fn test_slot_store_of_a_fresh_object_releases_the_displaced_object() {
    let user = "fn replaceAt(mut h : Holder) : void { h.kids[0] = new Card(2); }";
    assert_eq!(slot_reclaims_in("replaceAt", user), 1);
}

/// The slot's old object is named by `k`, which is returned: the caller holds
/// it, so the store must not release it.
#[test]
fn test_slot_store_whose_displaced_object_is_returned_is_left_alone() {
    let user = "fn keepAt(mut h : Holder) : Card {
    let k = h.kids[0];
    h.kids[0] = new Card(2);
    return k;
}";
    let replaced = "fn replaceAt(mut h : Holder) : void { h.kids[0] = new Card(2); }";
    assert_eq!(slot_reclaims_in("keepAt", user), 0);
    assert_eq!(slot_reclaims_in("replaceAt", replaced), 1);
}

#[test]
fn test_slot_store_inside_a_loop_releases_on_each_turn() {
    let user = "fn replaceEach(mut h : Holder, n : i32) : void {
    var i : i32 = 0;
    while (i < n) {
        h.kids[0] = new Card(i);
        i = i + 1;
    }
}";
    assert!(slot_reclaims_in("replaceEach", user) >= 1);
}

#[test]
fn test_slot_store_under_a_branch_releases_when_taken() {
    let user = "fn replaceIf(mut h : Holder, c : bool) : void {
    if (c) { h.kids[1] = new Card(4); }
}";
    assert!(slot_reclaims_in("replaceIf", user) >= 1);
}

/// Reading the slot's object after the store, through a name bound before it,
/// keeps that object alive.
#[test]
fn test_slot_store_read_through_a_name_after_the_store_is_left_alone() {
    let user = "fn staleAt(mut h : Holder) : i32 {
    let k = h.kids[1];
    h.kids[1] = new Card(3);
    return k.v;
}";
    let replaced = "fn replaceAt(mut h : Holder) : void { h.kids[1] = new Card(3); }";
    assert_eq!(slot_reclaims_in("staleAt", user), 0);
    assert_eq!(slot_reclaims_in("replaceAt", replaced), 1);
}
