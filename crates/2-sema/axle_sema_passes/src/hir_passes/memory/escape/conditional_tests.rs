//! A conditional value (`?:`, `match`, `??`) escapes its arms only when the
//! conditional itself reaches an escape position, directly or through a
//! binding that holds it.

use axle_common::Mutability;
use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirConditional, HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

use super::tests::{
    analyse_then_promote, heap_node, make_program_with_body, sp, tiers, HEAP, STACK,
};
use crate::tests::{analyze_code, user_fn};

const CLASSES: &str = "class A { pub(file) v : i32; A(v : i32) { self.v = v; } }
class Holder {
    pub(file) n : A | null;
    pub(file) kept : A | null;
    Holder() { }
    pub fn take(mut self, own a : A) : void { self.kept = a; }
}
";

/// The tier of every allocation in `function`, for `CLASSES` followed by `body`.
fn tiers_of(body: &str, function: &str) -> Vec<&'static str> {
    let source = format!("{CLASSES}\n{body}");
    let program = analyze_code(&source).expect("the fixture compiles");
    tiers(user_fn(&program, function))
}

/// `let n = c ? new A(1) : new A(2); return n.v;` — the value never leaves the
/// frame, so both arms are stack-resident.
#[test]
fn test_escape_conditional_ternary_confined_arms_stay_off_the_heap() {
    let tiers = tiers_of(
        "fn f(c : bool) : i32 {
    let n : A = c ? new A(1) : new A(2);
    return n.v;
}",
        "f",
    );
    assert_eq!(tiers, vec![STACK, STACK]);
}

#[test]
fn test_escape_conditional_match_confined_arms_stay_off_the_heap() {
    let tiers = tiers_of(
        "fn f(k : i32) : i32 {
    let n : A = match k { 1 => new A(1), _ => new A(2) };
    return n.v;
}",
        "f",
    );
    assert_eq!(tiers, vec![STACK, STACK]);
}

#[test]
fn test_escape_conditional_null_coalesce_confined_arm_stays_off_the_heap() {
    let tiers = tiers_of(
        "fn f() : i32 {
    let m : A | null = null;
    let n : A = m ?? new A(2);
    return n.v;
}",
        "f",
    );
    assert_eq!(tiers, vec![STACK]);
}

/// Control: the conditional is returned, so each arm escapes.
#[test]
fn test_escape_conditional_returned_directly_escapes_every_arm() {
    let tiers = tiers_of(
        "fn f(c : bool) : A { return c ? new A(1) : new A(2); }",
        "f",
    );
    assert_eq!(tiers, vec![HEAP, HEAP]);
}

/// Control: the conditional is bound and the binding is returned.
#[test]
fn test_escape_conditional_alias_then_return_escapes_every_arm() {
    let tiers = tiers_of(
        "fn f(c : bool) : A {
    let n : A = c ? new A(1) : new A(2);
    return n;
}",
        "f",
    );
    assert_eq!(tiers, vec![HEAP, HEAP]);
}

/// Control: the binding is re-bound, then the second binding is returned.
#[test]
fn test_escape_conditional_alias_chain_then_return_escapes_every_arm() {
    let tiers = tiers_of(
        "fn f(c : bool) : A {
    let n : A = c ? new A(1) : new A(2);
    let m : A = n;
    return m;
}",
        "f",
    );
    assert_eq!(tiers, vec![HEAP, HEAP]);
}

/// Control: the conditional is stored into a field of the receiver.
#[test]
fn test_escape_conditional_stored_into_a_field_escapes_every_arm() {
    let tiers = tiers_of(
        "fn put(mut h : Holder, c : bool) : void { h.n = c ? new A(1) : new A(2); }",
        "put",
    );
    assert_eq!(tiers, vec![HEAP, HEAP]);
}

/// Control: the binding holding the conditional is stored into a field.
#[test]
fn test_escape_conditional_alias_then_field_store_escapes_every_arm() {
    let tiers = tiers_of(
        "fn put(mut h : Holder, c : bool) : void {
    let n : A = c ? new A(1) : new A(2);
    h.n = n;
}",
        "put",
    );
    assert_eq!(tiers, vec![HEAP, HEAP]);
}

/// Control: the conditional is the argument of an `own` parameter.
#[test]
fn test_escape_conditional_passed_to_an_own_parameter_escapes_every_arm() {
    let tiers = tiers_of(
        "fn give(mut h : Holder, c : bool) : void { h.take(c ? new A(1) : new A(2)); }",
        "give",
    );
    assert_eq!(tiers, vec![HEAP, HEAP]);
}

/// Control: the binding holding the conditional is the argument of an `own`
/// parameter.
#[test]
fn test_escape_conditional_alias_then_own_argument_escapes_every_arm() {
    let tiers = tiers_of(
        "fn give(mut h : Holder, c : bool) : void {
    let n : A = c ? new A(1) : new A(2);
    h.take(own n);
}",
        "give",
    );
    assert_eq!(tiers, vec![HEAP, HEAP]);
}

/// Control: a conditional nested in a conditional escapes all three leaves.
#[test]
fn test_escape_conditional_nested_returned_escapes_every_leaf() {
    let tiers = tiers_of(
        "fn f(c : bool, d : bool) : A { return c ? (d ? new A(1) : new A(2)) : new A(3); }",
        "f",
    );
    assert_eq!(tiers, vec![HEAP, HEAP, HEAP]);
}

/// Control: a binding reassigned a conditional, then returned.
#[test]
fn test_escape_conditional_reassigned_then_returned_escapes_every_arm() {
    let tiers = tiers_of(
        "fn f(c : bool) : A {
    var n : A = new A(0);
    n = c ? new A(1) : new A(2);
    return n;
}",
        "f",
    );
    assert_eq!(tiers, vec![HEAP, HEAP, HEAP]);
}

/// Control: a parameter slot assigned a conditional, then returned.
#[test]
fn test_escape_conditional_assigned_to_a_parameter_then_returned_escapes_every_arm() {
    let tiers = tiers_of(
        "fn f(own p : A, c : bool) : A {
    var curP = p;
    curP = c ? new A(1) : new A(2);
    return curP;
}",
        "f",
    );
    assert_eq!(tiers, vec![HEAP, HEAP]);
}

/// An arm that runs statements and then gives a name declared around the choice leaves
/// that object where a plain arm would: `n` never leaves the frame.
#[test]
fn test_escape_conditional_arm_ending_with_an_outer_name_stays_off_the_heap() {
    let bodies = [
        "let a = new A(1); let n = match k { 0 => { let s = a.v; a; }, _ => new A(2) }; return n.v;",
        "let a = new A(1); let n = match k { 0 => new A(2), _ => { let s = a.v; a; } }; return n.v;",
        "let a = new A(1); let b = new A(2); let n = match k { 0 => { let s = a.v; a; }, _ => { let s = b.v; b; } }; return n.v;",
        "let a = new A(1); let b = new A(2); let n = match k { 0 => { let s = a.v; s == 1 ? a : b; }, _ => b }; return n.v;",
    ];
    for body in bodies {
        let tiers = tiers_of(&format!("fn f(k : i32) : i32 {{ {body} }}"), "f");
        assert_eq!(tiers, vec![STACK, STACK], "{body}");
    }
}

/// Control: the same arm escapes its object as soon as the choice leaves the frame, by
/// itself, through its name, into a field, or into an `own` parameter.
#[test]
fn test_escape_conditional_arm_ending_with_an_outer_name_escapes_with_the_choice() {
    const CHOICE: &str = "match k { 0 => { let s = a.v; a; }, _ => new A(2) }";
    let functions = [
        format!("fn f(k : i32) : A {{ let a = new A(1); return {CHOICE}; }}"),
        format!("fn f(k : i32) : A {{ let a = new A(1); let n = {CHOICE}; return n; }}"),
        format!("fn f(k : i32, mut h : Holder) : void {{ let a = new A(1); h.n = {CHOICE}; }}"),
        format!("fn f(k : i32, mut h : Holder) : void {{ let a = new A(1); h.take({CHOICE}); }}"),
    ];
    for function in functions {
        assert_eq!(tiers_of(&function, "f"), vec![HEAP, HEAP], "{function}");
    }
}

/// Control: a name the block declares ends with it, so what it holds leaves the block.
#[test]
fn test_escape_conditional_arm_ending_with_its_own_name_escapes_when_returned() {
    let tiers = tiers_of(
        "fn f(k : i32) : A {
    return match k { 0 => { let a = new A(1); let s = a.v; a; }, _ => new A(2) };
}",
        "f",
    );
    assert_eq!(tiers, vec![HEAP, HEAP]);
}

fn owned() -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(TypeId::new(0))))
}

fn node(id: u32, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(id), sp(), owned(), kind)
}

/// `let n = c ? { …; new T() } : new T(); return n;` built by hand: a block arm
/// is reached through the binding like any other arm.
#[test]
fn test_escape_conditional_block_arm_reached_through_a_binding_escapes() {
    let ty = TypeId::new(0);
    let mut arm = HirBlock::new(vec![], sp());
    arm.result = Some(Box::new(heap_node(1, ty)));
    let conditional = node(
        3,
        HirExprKind::Ternary(HirConditional {
            cond: Box::new(HirExpr::new(
                HirNodeId::new(4),
                sp(),
                HirType::Bool,
                HirExprKind::BoolLiteral(true),
            )),
            then_expr: Box::new(node(5, HirExprKind::Block(Box::new(arm)))),
            else_expr: Box::new(heap_node(2, ty)),
        }),
    );
    let local = LocalId::new(0);
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            name: "n".into(),
            ty: owned(),
            mutability: Mutability::Mutable,
            init: Some(conditional),
        }),
        sp(),
    );
    let ret = HirStmt::new(
        HirStmtKind::Return(Some(node(6, HirExprKind::Local(local)))),
        sp(),
    );
    let mut program = make_program_with_body(HirBlock::new(vec![decl, ret], sp()));
    analyse_then_promote(&mut program);
    assert_eq!(tiers(&program.functions[0]), vec![HEAP, HEAP]);
}
