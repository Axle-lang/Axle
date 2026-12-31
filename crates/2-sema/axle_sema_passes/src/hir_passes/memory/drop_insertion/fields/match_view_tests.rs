//! What a pattern binds inside a field, off real front-end output.
//!
//! `match (h.slot) { Full(p) => … }` names the object the field owns without a `let`. A
//! store into the field releases the payload it displaces only where no such name can
//! still be read.

use axle_hir::stmt::HirStmtKind;

use crate::tests;

const HOLDER: &str = "class Part {
    pub value : i32;
    pub cells : i32[];
    Part(value : i32) { self.value = value; self.cells = [value]; }
    pub fn doubled(self) : i32 { return self.value * 2; }
}
enum Slot { Empty, Full(Part), Number(i32), Two(Part, i32) }
class Holder {
    pub slot : Slot;
    Holder() { self.slot = Slot::Full(new Part(7)); }
    pub fn view(self) : Slot { return self.slot; }
}
class Outer {
    pub inner : Holder;
    Outer() { self.inner = new Holder(); }
}
fn valueOf(p : Part) : i32 { return p.value; }
fn replace(mut h : Holder) : i32 { h.slot = Slot::Full(new Part(8)); return 0; }
";

/// Whether the store of `replace` releases the payload it displaces, in a program that
/// also holds `fn job(h : Holder, o : Outer) : i32 { <body> }`, each `mut` when it is
/// replaced.
fn a_replaced_payload_is_released(body: &str) -> bool {
    let convention = |name: &str| match body.contains(&format!("mut {name}")) {
        true => "mut ",
        false => "",
    };
    let [holder, outer] = ["h", "o"].map(convention);
    let program = tests::analyze_code_uninlined(&format!(
        "{HOLDER}fn job({holder}h : Holder, {outer}o : Outer) : i32 {{ {body} }}
fn main() : i32 {{ return 0; }}"
    ));
    let releases = tests::count_stmts(&program, "replace", |kind| {
        matches!(kind, HirStmtKind::DropEnumPayload { .. })
    });
    releases > 0
}

#[test]
fn test_match_view_replaced_in_its_arm_leaves_the_payload() {
    let bodies = [
        "match (h.slot) { Slot::Full(p) => { replace(mut h); return p.value; } _ => {} } return 0;",
        "match (h.slot) { Slot::Full(p) => { return replace(mut h) + valueOf(p); } _ => {} } return 0;",
        "match (h.slot) { Slot::Two(p, n) => { replace(mut h); return p.value + n; } _ => {} } return 0;",
        // As a value, and as an operand of one.
        "let seen = match (h.slot) { Slot::Full(p) => { replace(mut h); valueOf(p); } _ => 0 }; return seen;",
        "return 1 + match (h.slot) { Slot::Full(p) => { replace(mut h); valueOf(p); } _ => 0 };",
        // Through a second name, and what is read out of the first.
        "match (h.slot) { Slot::Full(p) => { let q = p; replace(mut h); return q.value; } _ => {} } return 0;",
        "match (h.slot) { Slot::Full(p) => { let c = p.cells; replace(mut h); return c[0]; } _ => {} } return 0;",
        // The field is reached through a call, or through another object.
        "match (h.view()) { Slot::Full(p) => { replace(mut h); return p.value; } _ => {} } return 0;",
        "match (o.inner.slot) { Slot::Full(p) => { replace(mut o.inner); return p.value; } _ => {} } return 0;",
        // The whole value, bound under another name.
        "match (h.slot) { all => { replace(mut h); return match (all) { Slot::Full(p) => p.value, _ => 0 }; } }",
        // The next turn of a loop inside the arm reads it again.
        "var s = 0; match (h.slot) { Slot::Full(p) => { for i of 0..3 { s += p.value; replace(mut h); } } _ => {} } return s;",
        // A `defer` reads it on the way out.
        "match (h.slot) { Slot::Full(p) => { defer valueOf(p); replace(mut h); } _ => {} } return 0;",
        // A `match` in the arm of another one.
        "match (h.slot) { Slot::Full(p) => { match (o.inner.slot) { Slot::Full(q) => { replace(mut h); return p.value + q.value; } _ => {} } } _ => {} } return 0;",
    ];
    for body in bodies {
        assert!(!a_replaced_payload_is_released(body), "{body}");
    }
}

/// The payload leaves the arm under a name the walk stops following.
#[test]
fn test_match_view_kept_past_its_arm_leaves_the_payload() {
    let bodies = [
        "let kept = match (h.slot) { Slot::Full(p) => p, _ => new Part(1) }; replace(mut h); return kept.value;",
        "var kept = new Part(1); match (h.slot) { Slot::Full(p) => { kept = p; } _ => {} } replace(mut h); return kept.value;",
    ];
    for body in bodies {
        assert!(!a_replaced_payload_is_released(body), "{body}");
    }
}

#[test]
fn test_match_view_dead_before_the_store_releases_the_payload() {
    let bodies = [
        "match (h.slot) { Slot::Full(p) => { return p.value; } _ => {} } return 0;",
        "match (h.slot) { Slot::Full(p) => { return valueOf(p) + p.doubled() + p.cells[0]; } _ => {} } return 0;",
        // The last read of the arm comes first.
        "match (h.slot) { Slot::Full(p) => { let n = p.value; replace(mut h); return n; } _ => {} } return 0;",
        // The store is in another arm, on either side.
        "match (h.slot) { Slot::Full(p) => { return p.value; } Slot::Empty => { replace(mut h); } _ => {} } return 0;",
        "match (h.slot) { Slot::Empty => { replace(mut h); } Slot::Full(p) => { return p.value; } _ => {} } return 0;",
        // Or after the whole `match`.
        "let n = match (h.slot) { Slot::Full(p) => p.value, _ => 0 }; replace(mut h); return n;",
        // Each turn matches again.
        "var s = 0; for i of 0..3 { match (h.slot) { Slot::Full(p) => { s += p.value; replace(mut h); } _ => {} } } return s;",
        // A number is a copy.
        "match (h.slot) { Slot::Number(n) => { replace(mut h); return n; } _ => {} } return 0;",
        "return match (h.slot) { Slot::Number(n) => n, _ => 0 };",
    ];
    for body in bodies {
        assert!(a_replaced_payload_is_released(body), "{body}");
    }
}
