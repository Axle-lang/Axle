//! A `return` that hands out an object read out of a field of a holder the body
//! releases, read off real front-end output: the field is emptied before the
//! holder's release, and the caller owns what comes back. Every shape that
//! could leave a second owner or a reader of the emptied field keeps the holder
//! instead.

use axle_hir::expr::{HirExprKind, HirLValue};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor;
use axle_hir::visitor::HirVisit;

use crate::tests;

/// A holder whose destructor releases the object it was built with.
const CLASSES: &str = "class Leaf {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
}
class Branch {
    pub leaf : Leaf;
    pub n : i32;
    constructor(own l : Leaf) { self.leaf = l; self.n = 3; }
}
";

/// `true` for a store of `null` into a field.
fn empties_a_field(kind: &HirStmtKind) -> bool {
    let HirStmtKind::Expression(e) = kind else {
        return false;
    };
    let HirExprKind::Assign(store) = &e.kind else {
        return false;
    };
    matches!(store.target, HirLValue::Field { .. })
        && matches!(store.value.kind, HirExprKind::NullLiteral)
}

/// `true` for the release of an object, on the heap or in a stack slot: a
/// holder no return lets escape is promoted to the frame.
fn releases_an_object(kind: &HirStmtKind) -> bool {
    matches!(
        kind,
        HirStmtKind::DropOwnedObject { .. } | HirStmtKind::StackDtor { .. }
    )
}

/// What one statement does to a field or an object, in the order the body
/// writes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    EmptiesAField,
    ReleasesAnObject,
}

/// The events of one body, in statement order at any depth.
struct Events {
    seen: Vec<Event>,
}

impl HirVisit for Events {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if empties_a_field(&stmt.kind) {
            self.seen.push(Event::EmptiesAField);
        }
        if releases_an_object(&stmt.kind) {
            self.seen.push(Event::ReleasesAnObject);
        }
        visitor::walk_hir_stmt(self, stmt);
    }
}

/// The events of `function` in `program`.
fn events_of(program: &HirProgram, function: &str) -> Vec<Event> {
    let mut events = Events { seen: Vec::new() };
    visitor::walk_hir_block(&mut events, &tests::user_fn(program, function).body);
    events.seen
}

/// The events of `function` in `CLASSES` followed by `user`, analysed without
/// inlining so each function keeps its own body.
fn uninlined_events(user: &str, function: &str) -> Vec<Event> {
    let program = tests::analyze_code_uninlined(&format!("{CLASSES}{user}"));
    events_of(&program, function)
}

/// A function reading one result of `taker` and releasing it.
fn caller_of(taker: &str) -> String {
    format!(
        "fn caller() : i32 {{
    let p : Leaf = {taker}();
    return p.v;
}}
"
    )
}

const THROUGH_A_NAME: &str = "fn viaName() : Leaf {
    let b : Branch = new Branch(new Leaf(5));
    let t : Leaf = b.leaf;
    return t;
}
";

const BARE: &str = "fn bare() : Leaf {
    let b : Branch = new Branch(new Leaf(5));
    return b.leaf;
}
";

/// The field returned through the one name bound to it leaves its holder
/// before the holder is released, and the caller releases it.
#[test]
fn test_taken_field_a_field_returned_through_a_name_leaves_its_holder() {
    let source = format!("{THROUGH_A_NAME}{}", caller_of("viaName"));
    assert_eq!(
        uninlined_events(&source, "viaName"),
        vec![Event::EmptiesAField, Event::ReleasesAnObject],
        "the field is emptied, then the holder released"
    );
    assert_eq!(
        uninlined_events(&source, "caller"),
        vec![Event::ReleasesAnObject],
        "the caller owns the object it was handed"
    );
}

/// The same field returned bare.
#[test]
fn test_taken_field_a_field_returned_bare_leaves_its_holder() {
    let source = format!("{BARE}{}", caller_of("bare"));
    assert_eq!(
        uninlined_events(&source, "bare"),
        vec![Event::EmptiesAField, Event::ReleasesAnObject]
    );
    assert_eq!(
        uninlined_events(&source, "caller"),
        vec![Event::ReleasesAnObject]
    );
}

/// A holder handed to a call may be kept by it, or read there after the
/// return: the field stays, and so does the holder.
#[test]
fn test_taken_field_a_holder_handed_to_a_call_keeps_its_field() {
    let source = "fn look(b : Branch) : i32 { return b.n; }
fn lent() : Leaf {
    let b : Branch = new Branch(new Leaf(5));
    let n : i32 = look(b);
    let t : Leaf = b.leaf;
    return t;
}
";
    assert!(!uninlined_events(source, "lent").contains(&Event::EmptiesAField));
}

/// A name relayed into a second one is a second reader the census does not
/// follow: the field stays.
#[test]
fn test_taken_field_a_name_relayed_again_keeps_its_field() {
    let source = "fn relayed() : Leaf {
    let b : Branch = new Branch(new Leaf(5));
    let t : Leaf = b.leaf;
    let u : Leaf = t;
    return u;
}
";
    assert!(!uninlined_events(source, "relayed").contains(&Event::EmptiesAField));
}

/// A user `drop()` may read the field: emptying it would hand that body a null.
#[test]
fn test_taken_field_a_holder_with_a_user_drop_keeps_its_field() {
    let source = "class Watched {
    pub leaf : Leaf;
    pub seen : i32;
    constructor(own l : Leaf) { self.leaf = l; self.seen = 0; }
    drop() { self.seen = self.leaf.v; }
}
fn watched() : Leaf {
    let w : Watched = new Watched(new Leaf(5));
    let t : Leaf = w.leaf;
    return t;
}
";
    assert!(!uninlined_events(source, "watched").contains(&Event::EmptiesAField));
}

/// A getter relayed through a local (`let d = h.leafOf(); return d;`) must
/// never release the holder with the object still in it, whether the getter is
/// inlined into a field read or kept as a call.
#[test]
fn test_taken_field_a_getter_relayed_through_a_local_never_releases_the_returned_object() {
    let source = format!(
        "{CLASSES}class Holder {{
    pub leaf : Leaf;
    constructor(own l : Leaf) {{ self.leaf = l; }}
    pub fn leafOf(self) : Leaf {{ return self.leaf; }}
}}
fn relayed() : Leaf {{
    let h : Holder = new Holder(new Leaf(5));
    let d : Leaf = h.leafOf();
    return d;
}}
"
    );
    let program = tests::analyze_code(&source).expect("the fixture compiles");
    let events = events_of(&program, "relayed");
    let released = events.iter().position(|e| *e == Event::ReleasesAnObject);
    let emptied = events.iter().position(|e| *e == Event::EmptiesAField);
    let safe = match (emptied, released) {
        (_, None) => true,
        (Some(emptied), Some(released)) => emptied < released,
        (None, Some(_)) => false,
    };
    assert!(
        safe,
        "the holder is released with the returned object in it: {events:?}"
    );
}
