//! A call that hands one of its arguments back keeps that one, and no other.

use axle_hir::stmt::HirStmtKind;

use crate::tests::{analyze_code_uninlined, count_stmts};

const TYPES: &str =
    "class Node { pub v : i32; Node(v : i32) { self.v = v; } drop() { note(self.v); } }
class Desk {
    pub n : i32;
    Desk() { self.n = 1; }
    pub fn me(self, a : Node) : Desk { return self; }
    pub fn again(self, a : Node) : Desk { return self.me(a); }
    pub fn either(self, a : Node, other : Desk) : Desk {
        if (a.v > 3) { return other.me(a); }
        return self;
    }
}
class Lock { pub n : i32; Lock() { self.n = 1; } }
class Safe {
    pub lock : Shared<Lock>;
    Safe(l : Shared<Lock>) { self.lock = l; }
    pub fn lockOf(self, a : Node) : Shared<Lock> { return self.lock; }
}
fn note(v : i32) : void { }
fn first(t : string, a : Node) : string { return t; }
fn last(a : Node, t : string) : string { return t; }
fn back(l : Shared<Lock>, a : Node) : Shared<Lock> { return l; }
fn again(l : Shared<Lock>, a : Node) : Shared<Lock> { return back(l, a); }
fn perhaps(l : Shared<Lock>, a : Node) : Shared<Lock> | null {
    if (a.v > 3) { return null; }
    return l;
}
fn eitherLock(l : Shared<Lock>, m : Shared<Lock>, a : Node) : Shared<Lock> {
    if (a.v > 3) { return m; }
    return l;
}
fn minted(a : Node) : Shared<Lock> { return share new Lock(); }
";

/// The nodes `job` releases when it binds `value` to a name it reads through `read`.
fn nodes_released_around(value: &str, read: &str) -> usize {
    let source = format!(
        "{TYPES}fn job(d : Desk, o : Desk, t : string, s : Shared<Lock>, safe : Safe, k : i32) : i64 {{
    let l = {value};
    return l.{read} as i64;
}}
fn main() : i32 {{ return 0; }}
"
    );
    let program = analyze_code_uninlined(&source);
    count_stmts(&program, "job", |kind| {
        matches!(
            kind,
            HirStmtKind::DropOwnedObject { .. } | HirStmtKind::StackDtor { .. }
        )
    })
}

fn beside_a_desk(value: &str) -> usize {
    nodes_released_around(value, "n")
}

fn beside_a_text(value: &str) -> usize {
    nodes_released_around(value, "byteLength")
}

#[test]
fn test_handed_back_operand_the_other_one_is_released_in_an_arm() {
    for value in [
        "k == 0 ? d : d.me(new Node(1))",
        "k == 0 ? d.me(new Node(1)) : d",
        "match (k) { 0 => d, _ => d.me(new Node(1)) }",
        "k == 0 ? d : d.again(new Node(1))",
    ] {
        assert_eq!(beside_a_desk(value), 1, "`{value}`");
    }
}

#[test]
fn test_handed_back_operand_each_arm_releases_what_it_made() {
    for value in [
        "k == 0 ? d.me(new Node(1)) : o.me(new Node(2))",
        "k == 0 ? d : d.me(new Node(1)).me(new Node(2))",
        "match (k) { 0 => d.me(new Node(1)), 1 => d, _ => o.again(new Node(2)) }",
    ] {
        assert_eq!(beside_a_desk(value), 2, "`{value}`");
    }
}

#[test]
fn test_handed_back_operand_a_text_releases_the_object_beside_it() {
    for value in [
        "k == 0 ? t : first(t, new Node(1))",
        "k == 0 ? t : last(new Node(1), t)",
        "match (k) { 0 => t, _ => first(t, new Node(1)) }",
    ] {
        assert_eq!(beside_a_text(value), 1, "`{value}`");
    }
}

/// The result holds a count of its own, whichever handle it was read from, so nothing the
/// call was given has to outlive the arm.
#[test]
fn test_handed_back_operand_beside_a_counted_handle_is_released_in_an_arm() {
    for value in [
        "k == 0 ? s : back(s, new Node(1))",
        "k == 0 ? back(s, new Node(1)) : s",
        "match (k) { 0 => s, _ => back(s, new Node(1)) }",
        "k == 0 ? s : again(s, new Node(1))",
        "k == 0 ? s : safe.lockOf(new Node(1))",
        "k == 0 ? s : eitherLock(s, safe.lock, new Node(1))",
        "k == 0 ? s : minted(new Node(1))",
        "perhaps(s, new Node(1)) ?? s",
        "back(s, new Node(1))",
    ] {
        assert_eq!(beside_a_desk(value), 1, "`{value}`");
    }
}

#[test]
fn test_handed_back_operand_of_two_counted_calls_releases_both() {
    for value in [
        "k == 0 ? s : back(back(s, new Node(1)), new Node(2))",
        "k == 0 ? back(s, new Node(1)) : safe.lockOf(new Node(2))",
    ] {
        assert_eq!(beside_a_desk(value), 2, "`{value}`");
    }
}

/// The same call with no choice around it, and a choice that makes nothing.
#[test]
fn test_handed_back_operand_outside_an_arm_is_released_too() {
    assert_eq!(beside_a_desk("d.me(new Node(1))"), 1);
    assert_eq!(beside_a_desk("k == 0 ? d : o"), 0);
}

/// A callee that hands back one argument or another has no single answer, so every
/// operand is withheld: a leak, never a second release.
#[test]
fn test_handed_back_operand_of_a_callee_with_two_answers_withholds_every_operand() {
    assert_eq!(beside_a_desk("k == 0 ? d : d.either(new Node(1), o)"), 0);
    assert_eq!(beside_a_desk("k == 0 ? d : d.me(new Node(1))"), 1);
}
