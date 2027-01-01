//! What a `synchronized` operand makes on its way to the lock is released.
//!
//! An operand that computes its object goes through a variable of its own, so the passes
//! that release what an expression makes see a `let`. A name, or a field read off one,
//! makes nothing and stays where it is written.

use axle_hir::stmt::HirStmtKind;

use super::{analyze_code_uninlined, count_stmts};

const TYPES: &str =
    "class Node { pub v : i32; Node(v : i32) { self.v = v; } drop() { sink(self.v); } }
class Lock { pub n : i32; Lock() { self.n = 0; } }
class Desk { pub lock : Shared<Lock>; Desk(l : Shared<Lock>) { self.lock = l; } }
fn sink(v : i32) { }
fn pick(m : Shared<Lock>, a : Node) : Shared<Lock> { return m; }
";

/// What `held` counts in a function that takes the lock `operand` names.
fn counted(operand: &str, held: impl Fn(&HirStmtKind) -> bool) -> usize {
    let source = format!(
        "{TYPES}fn guarded(m : Shared<Lock>, d : Desk, k : i32) : i32 {{
    var s = 0;
    synchronized ({operand}) {{ s = s + 1; }}
    return s;
}}
fn main() : i32 {{
    let m = share new Lock();
    return guarded(m, new Desk(m), 0) - 1;
}}
"
    );
    count_stmts(&analyze_code_uninlined(&source), "guarded", held)
}

fn releases_an_object(kind: &HirStmtKind) -> bool {
    matches!(
        kind,
        HirStmtKind::DropOwnedObject { .. } | HirStmtKind::StackDtor { .. }
    )
}

fn declares_a_lock(kind: &HirStmtKind) -> bool {
    matches!(kind, HirStmtKind::VariableDecl(decl) if decl.name == "__lock")
}

#[test]
fn test_synchronized_operand_releases_the_object_it_made() {
    let operands = [
        "pick(m, new Node(3))",
        "match (k) { 0 => { let a = new Node(3); s = a.v; m; }, _ => m }",
        "pick(pick(m, new Node(3)), new Node(4))",
    ];
    for operand in operands {
        let made = operand.matches("new Node").count();
        assert_eq!(counted(operand, releases_an_object), made, "`{operand}`");
    }
}

#[test]
fn test_synchronized_operand_that_is_a_place_is_not_named() {
    for operand in ["m", "d.lock"] {
        assert_eq!(counted(operand, declares_a_lock), 0, "`{operand}`");
    }
    assert_eq!(counted("pick(m, new Node(3))", declares_a_lock), 1);
}

#[test]
fn test_synchronized_operand_that_is_a_choice_is_named_whole() {
    for operand in [
        "k == 0 ? m : pick(m, new Node(5))",
        "match (k) { 0 => m, _ => pick(m, new Node(6)) }",
    ] {
        assert_eq!(counted(operand, declares_a_lock), 1, "`{operand}`");
    }
    assert_eq!(counted("m", declares_a_lock), 0);
}

#[test]
fn test_synchronized_operand_that_is_a_name_releases_nothing() {
    assert_eq!(counted("m", releases_an_object), 0);
    assert_eq!(counted("pick(m, new Node(3))", releases_an_object), 1);
}
