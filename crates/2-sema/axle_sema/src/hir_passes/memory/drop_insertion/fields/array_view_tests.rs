//! A whole dynamic array read of a field into a local, read off real front-end
//! output.
//!
//! The local is a view of the buffer the field owns. Reading it in place (an
//! index, a length, a loop) keeps the field single-owner, so a store that
//! replaces the buffer still releases the one it displaces. A view that leaves
//! the function, or that a store into the field may outlive, makes the field
//! shared, and the displaced buffer is left alone.

use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{HirProgram, HirStmt, HirStmtKind};

use crate::tests;

/// The class the cases read a field of, with the method that replaces it.
const RING: &str = "class Ring {
    pub(file) cells : i64[];
    constructor(size : i64) { self.cells = new i64[size]; }
    pub fn grow(mut self, size : i64) : void {
        let mut bigger : i64[] = new i64[size];
        for (i of 0..self.cells.length) { bigger[i] = self.cells[i]; }
        self.cells = bigger;
    }
}
";

/// Counts the array releases at any depth.
#[derive(Default)]
struct ArrayReleases {
    count: usize,
}

impl HirVisit for ArrayReleases {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(stmt.kind, HirStmtKind::FreeArray { .. }) {
            self.count += 1;
        }
        walk_hir_stmt(self, stmt);
    }
}

/// Whether `Ring.grow` releases the buffer its store displaces.
fn grow_releases_the_displaced_buffer(program: &HirProgram) -> bool {
    let grow = program
        .functions
        .iter()
        .find(|f| f.name.ends_with("grow"))
        .expect("the fixture declares grow");
    let mut releases = ArrayReleases::default();
    releases.visit_block(&grow.body);
    releases.count > 0
}

/// Compiles `RING` followed by `user`, and answers
/// [`grow_releases_the_displaced_buffer`].
fn displaced_buffer_is_released(user: &str) -> bool {
    let program = tests::analyze_code_uninlined(&format!("{RING}{user}"));
    grow_releases_the_displaced_buffer(&program)
}

/// A view read by index and by length stays in the function, so the field
/// keeps one owner and its replaced buffer is released.
#[test]
fn test_array_view_read_in_place_keeps_the_displaced_release() {
    assert!(displaced_buffer_is_released(
        "fn total(r : Ring) : i64 {
    let c : i64[] = r.cells;
    let mut sum : i64 = 0;
    for (i of 0..c.length) { sum = sum + c[i]; }
    return sum;
}
fn main() : i32 {
    let mut r : Ring = new Ring(4);
    r.grow(8);
    return total(r) as i32;
}
"
    ));
}

/// A view handed back leaves the function: the buffer has a second holder.
#[test]
fn test_array_view_returned_drops_the_displaced_release() {
    assert!(!displaced_buffer_is_released(
        "fn handedBack(r : Ring) : i64[] {
    let c : i64[] = r.cells;
    return c;
}
fn main() : i32 { return 0; }
"
    ));
}

/// The function holding the view replaces the buffer under it: a read after
/// the store would read a released buffer, so the release is not emitted.
#[test]
fn test_array_view_outliving_a_store_drops_the_displaced_release() {
    assert!(!displaced_buffer_is_released(
        "fn stale(mut r : Ring) : i64 {
    let c : i64[] = r.cells;
    r.grow(8);
    return c[0];
}
fn main() : i32 { return 0; }
"
    ));
}

/// A class whose array field holds objects, with the method that replaces it.
const BAG: &str = "class Node {
    pub v : i64;
    constructor(v : i64) { self.v = v; }
}
class Bag {
    pub(file) items : Node[];
    constructor(size : i64) { self.items = new Node[size]; }
    pub fn grow(mut self, size : i64) : void {
        self.items = new Node[size];
    }
}
";

/// A view of a buffer of objects stays an alias: the slots' owner proof does
/// not see a store through the local, so the field keeps no release.
#[test]
fn test_array_view_of_objects_drops_the_displaced_release() {
    let program = tests::analyze_code_uninlined(&format!(
        "{BAG}fn first(b : Bag) : i64 {{
    let items : Node[] = b.items;
    return items.length;
}}
fn main() : i32 {{
    let mut b : Bag = new Bag(2);
    b.grow(4);
    return 0;
}}
"
    ));
    assert!(!grow_releases_the_displaced_buffer(&program));
}
