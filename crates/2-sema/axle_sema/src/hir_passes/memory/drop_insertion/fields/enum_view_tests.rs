//! A whole-enum read of a field into a local, read off real front-end output.
//!
//! The local is a view of the field's payload, which the holder's destructor
//! releases. The destructor keeps the release only where nothing can read the
//! payload after the holder is gone: the view is read in place, the holder is a
//! name that outlives the view, and nothing the function runs can release it.

use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{HirProgram, HirStmt, HirStmtKind};

use crate::tests;

/// The class the cases read a field of, with the enum payload it owns.
const HOLDER: &str = "class Node {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
}
enum Slot { Empty, Full(Node) }
class Holder {
    pub slot : Slot;
    constructor(n : i32) { self.slot = Slot::Full(new Node(n)); }
}
fn make(n : i32) : Holder {
    let h : Holder = new Holder(n);
    return h;
}
fn valueOf(s : Slot) : i32 {
    return match s { Slot::Full(n) => n.v, Slot::Empty => 100 };
}
";

/// Counts the statements that release an enum payload at any depth.
#[derive(Default)]
struct PayloadReleases {
    count: usize,
}

impl HirVisit for PayloadReleases {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(stmt.kind, HirStmtKind::DropEnumPayload { .. }) {
            self.count += 1;
        }
        walk_hir_stmt(self, stmt);
    }
}

/// Whether the destructor of `Holder` releases the enum payload its field holds.
fn destructor_releases_the_payload(program: &HirProgram) -> bool {
    let destructor = program
        .functions
        .iter()
        .find(|f| f.name == "Holder::__dtor")
        .expect("the fixture's class has a destructor");
    let mut releases = PayloadReleases::default();
    releases.visit_block(&destructor.body);
    releases.count > 0
}

/// Compiles `HOLDER` followed by `user`, and answers [`destructor_releases_the_payload`].
fn field_is_released(user: &str) -> bool {
    let program = tests::analyze_code_uninlined(&format!("{HOLDER}{user}"));
    destructor_releases_the_payload(&program)
}

/// A view only read through a `match` and a scalar binder cannot outlive the
/// holder's release, so the field is released.
#[test]
fn test_enum_view_read_in_place_keeps_the_field_released() {
    assert!(field_is_released(
        "fn main() : i32 {
    let h : Holder = make(5);
    let s : Slot = h.slot;
    return valueOf(s) - 5;
}
"
    ));
}

/// The view is matched in place and a binder is read as a number.
#[test]
fn test_enum_view_matched_with_a_scalar_binder_keeps_the_field_released() {
    assert!(field_is_released(
        "fn main() : i32 {
    let h : Holder = make(5);
    let s : Slot = h.slot;
    let n : i32 = match s { Slot::Full(p) => p.v, Slot::Empty => 100 };
    return n - 5;
}
"
    ));
}

/// A view handed back leaves the function, so the field is not released.
#[test]
fn test_enum_view_returned_disqualifies_the_field() {
    assert!(!field_is_released(
        "fn handedBack(h : Holder) : Slot {
    let s : Slot = h.slot;
    return s;
}
fn main() : i32 { return 0; }
"
    ));
}

/// A binder that takes the payload out of the view carries it away.
#[test]
fn test_enum_view_payload_binder_returned_disqualifies_the_field() {
    assert!(!field_is_released(
        "fn payload(h : Holder) : Node {
    let s : Slot = h.slot;
    return match s { Slot::Full(n) => n, Slot::Empty => new Node(0) };
}
fn main() : i32 { return 0; }
"
    ));
}

/// Replacing the holder releases it, and the field with it, under the view.
#[test]
fn test_enum_view_outliving_a_replaced_holder_disqualifies_the_field() {
    assert!(!field_is_released(
        "fn replaced() : i32 {
    let mut h : Holder = make(1);
    let s : Slot = h.slot;
    h = make(2);
    return valueOf(s);
}
fn main() : i32 { return 0; }
"
    ));
}

/// A holder read straight off a call in a `let` is named for the scope ahead
/// of the read, so the view is read while that name is alive, as with a named
/// holder.
#[test]
fn test_enum_view_of_a_call_result_holder_keeps_the_field_released() {
    assert!(field_is_released(
        "fn main() : i32 {
    let s : Slot = make(5).slot;
    return valueOf(s) - 5;
}
"
    ));
}

/// An arm of `?:` runs on some paths only, so nothing it evaluates is named
/// ahead of it: the holder there is a temporary, released at the end of the
/// statement that read it.
#[test]
fn test_enum_view_of_a_temporary_holder_disqualifies_the_field() {
    assert!(!field_is_released(
        "fn fromTemporary(c : bool) : i32 {
    let s : Slot = c ? make(1).slot : Slot::Empty;
    return valueOf(s);
}
fn main() : i32 { return 0; }
"
    ));
}
