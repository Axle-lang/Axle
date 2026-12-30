//! The loop recognisers against hand-built bodies: each test isolates one rule
//! of a module's conservatism note — a second write, an `&`, a branch around an
//! increment, a product of two moving values — and shows it refuses.

use std::collections::HashSet;

use axle_common::lang::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ops::{ArithOp, CastKind, CmpOp, CompoundOp, IncDecOp};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArithOverflow, OverflowSafety};

use axle_hir::expr::{
    HirArithBinary, HirAssignExpr, HirCastExpr, HirCmpBinary, HirCompoundExpr, HirExpr,
    HirExprKind, HirIncDecExpr, HirLValue,
};
use axle_hir::stmt::{
    HirBlock, HirForLoopStmt, HirIfStmt, HirStmt, HirStmtKind, HirVariableDecl, HirWhileStmt,
};

use axle_sema_kernel::induction::{LevelId, Poly};

use super::canon::{Canonicalizer, Level};
use super::counted::{self, CountDirection, CountedShape, LoopForm};
use super::cursor::{self, BodyLocals, CursorStep};
use crate::place::addr_taken::AddressTaken;

const I: LocalId = LocalId::new(0);
const N: LocalId = LocalId::new(1);
const C: LocalId = LocalId::new(2);
const X: LocalId = LocalId::new(3);

fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
}

fn local(id: LocalId) -> HirExpr {
    expr(HirType::I64, HirExprKind::Local(id))
}

fn int(v: i128) -> HirExpr {
    expr(HirType::I64, HirExprKind::IntLiteral(v))
}

fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    expr(
        HirType::I64,
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            signedness: Default::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I64,
            exactness: Default::default(),
        }),
    )
}

fn less(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    expr(
        HirType::Bool,
        HirExprKind::CmpBinary(HirCmpBinary {
            op: CmpOp::Less,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I64,
            signedness: Default::default(),
        }),
    )
}

fn assign(to: LocalId, value: HirExpr) -> HirExpr {
    expr(
        HirType::I64,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(to),
            value: Box::new(value),
        }),
    )
}

fn add_assign(to: LocalId, k: i128) -> HirExpr {
    expr(
        HirType::I64,
        HirExprKind::Compound(HirCompoundExpr {
            op: CompoundOp::Arith(ArithOp::Add),
            target: HirLValue::Local(to),
            value: Box::new(int(k)),
            exactness: Default::default(),
        }),
    )
}

fn inc(target: LocalId, op: IncDecOp) -> HirExpr {
    expr(
        HirType::I64,
        HirExprKind::IncDec(HirIncDecExpr {
            target: HirLValue::Local(target),
            op,
            exactness: Default::default(),
        }),
    )
}

fn step(local: LocalId) -> HirExpr {
    assign(local, arith(ArithOp::Add, self::local(local), int(1)))
}

fn stmt(e: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
}

fn block(stmts: Vec<HirStmt>) -> HirBlock {
    HirBlock::new(stmts, Span::dummy())
}

fn decl(local: LocalId, init: HirExpr) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            name: String::from("v"),
            ty: HirType::I64,
            init: Some(init),
            mutability: Mutability::Mutable,
        }),
        Span::dummy(),
    )
}

fn while_loop(body: Vec<HirStmt>) -> HirWhileStmt {
    HirWhileStmt {
        condition: less(local(I), local(N)),
        body: block(body),
        bounds_prechecks: Vec::new(),
        meta: Default::default(),
    }
}

fn i64_type(_: LocalId) -> Option<HirType> {
    Some(HirType::I64)
}

#[test]
fn test_of_while_step_last_is_counted() {
    let w = while_loop(vec![stmt(assign(X, local(I))), stmt(step(I))]);
    let shape = counted::of_while(&w, &AddressTaken::default()).expect("a counted while");
    assert_eq!(shape.form, LoopForm::While);
    assert_eq!(shape.induction, I);
    assert_eq!(shape.step, 1);
}

#[test]
fn test_of_while_compound_step_reads_its_literal() {
    let w = while_loop(vec![stmt(add_assign(I, 2))]);
    let shape = counted::of_while(&w, &AddressTaken::default()).expect("a counted while");
    assert_eq!(shape.step, 2);
}

/// `c += 1` under a wrapping meaning goes back to the bottom of the type, so it
/// is not a step a count may read.
#[test]
fn test_step_delta_wrapping_compound_is_not_a_step() {
    let compound = |meaning| {
        expr(
            HirType::I64,
            HirExprKind::Compound(HirCompoundExpr {
                op: CompoundOp::Arith(ArithOp::Add),
                target: HirLValue::Local(C),
                value: Box::new(int(1)),
                exactness: OverflowSafety::of(meaning),
            }),
        )
    };
    assert_eq!(
        counted::step_delta(&compound(ArithOverflow::Exact), C),
        Some(1)
    );
    assert_eq!(
        counted::step_delta(&compound(ArithOverflow::Wrapping), C),
        None
    );
}

#[test]
fn test_of_while_second_write_is_not_counted() {
    let w = while_loop(vec![stmt(assign(I, int(5))), stmt(step(I))]);
    assert!(counted::of_while(&w, &AddressTaken::default()).is_none());
}

#[test]
fn test_of_while_address_taken_induction_is_not_counted() {
    let w = while_loop(vec![stmt(step(I))]);
    let addr = AddressTaken {
        locals: HashSet::from([I]),
        ..Default::default()
    };
    assert!(counted::of_while(&w, &addr).is_none());
}

#[test]
fn test_of_for_body_write_is_not_counted() {
    let for_loop = |body| HirForLoopStmt {
        init: Some(Box::new(decl(I, int(0)))),
        condition: Some(less(local(I), local(N))),
        update: Some(inc(I, IncDecOp::PostInc)),
        body: block(body),
        bounds_prechecks: Vec::new(),
        meta: Default::default(),
    };
    let clean = for_loop(vec![stmt(assign(X, local(I)))]);
    let shape = counted::of_for(&clean, &AddressTaken::default()).expect("a counted for");
    assert_eq!(shape.form, LoopForm::For);
    let written = for_loop(vec![stmt(assign(I, int(0)))]);
    assert!(counted::of_for(&written, &AddressTaken::default()).is_none());
}

/// `for (i = n; 0 < i; i--)` counts down. The rising door refuses it, so no
/// consumer reasoning about a rising induction is handed it; the door that
/// reads either way names the direction, and a step away from the limit is no
/// count at all.
#[test]
fn test_of_for_either_way_reads_a_falling_count_the_rising_door_refuses() {
    let falling = |update| HirForLoopStmt {
        init: Some(Box::new(decl(I, local(N)))),
        condition: Some(less(int(0), local(I))),
        update: Some(update),
        body: block(vec![stmt(assign(X, local(I)))]),
        bounds_prechecks: Vec::new(),
        meta: Default::default(),
    };
    let down = falling(inc(I, IncDecOp::PostDec));
    assert!(counted::of_for(&down, &AddressTaken::default()).is_none());
    let counted =
        counted::of_for_either_way(&down, &AddressTaken::default()).expect("a falling counted for");
    assert_eq!(counted.direction, CountDirection::Down);
    assert_eq!((counted.shape.induction, counted.shape.step), (I, 1));
    let away = falling(inc(I, IncDecOp::PostInc));
    assert!(counted::of_for_either_way(&away, &AddressTaken::default()).is_none());
}

#[test]
fn test_cursor_scan_top_level_step_is_a_cursor() {
    let body = block(vec![stmt(assign(X, local(C))), stmt(add_assign(C, 3))]);
    let locals = cursor::scan(&body, &[], I, &AddressTaken::default(), &i64_type);
    let c = locals.cursor(C).expect("`c += 3` once per iteration");
    assert_eq!((c.step, c.at, c.spelled), (3, 1, CursorStep::Statement));
}

#[test]
fn test_cursor_scan_step_under_a_branch_is_not_a_cursor() {
    let guarded = HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: less(local(X), int(4)),
            then_block: block(vec![stmt(add_assign(C, 1))]),
            else_arm: None,
        }),
        Span::dummy(),
    );
    let body = block(vec![guarded]);
    let locals = cursor::scan(&body, &[], I, &AddressTaken::default(), &i64_type);
    assert!(locals.cursor(C).is_none());
}

#[test]
fn test_cursor_scan_embedded_step_records_its_phase() {
    let post = block(vec![stmt(assign(X, inc(C, IncDecOp::PostInc)))]);
    let locals = cursor::scan(&post, &[], I, &AddressTaken::default(), &i64_type);
    assert_eq!(
        locals.cursor(C).map(|c| c.spelled),
        Some(CursorStep::PostInExpr)
    );
    let pre = block(vec![stmt(assign(X, inc(C, IncDecOp::PreInc)))]);
    let locals = cursor::scan(&pre, &[], I, &AddressTaken::default(), &i64_type);
    assert_eq!(
        locals.cursor(C).map(|c| c.spelled),
        Some(CursorStep::PreInExpr)
    );
}

#[test]
fn test_cursor_scan_single_initialiser_is_derived() {
    let body = block(vec![decl(X, arith(ArithOp::Mul, local(I), int(2)))]);
    let locals = cursor::scan(&body, &[], I, &AddressTaken::default(), &i64_type);
    assert!(locals.derived(X).is_some());
}

/// A one-level nest over `for (i of 0..n)`, every place invariant.
fn canon_of(e: &HirExpr) -> Option<Poly<super::canon::AtomKey>> {
    let limit = local(N);
    let shape = CountedShape {
        form: LoopForm::ForOf,
        induction: I,
        induction_ty: HirType::I64,
        first: int(0),
        limit: &limit,
        compare_ty: HirType::I64,
        step: 1,
    };
    let locals = BodyLocals::default();
    let always = |_: &HirExpr| true;
    let canonicalizer = Canonicalizer {
        levels: vec![Level {
            id: LevelId(0),
            shape: &shape,
            start: Poly::zero(),
            locals: &locals,
            position: 0,
        }],
        entries: HashSet::new(),
        invariant: &always,
    };
    let canon = canonicalizer.canon(e)?;
    assert_eq!(
        canon.value.stride_of(LevelId(0)),
        1,
        "one step of `i` per iteration"
    );
    Some(canon.value.invariant_part().clone())
}

#[test]
fn test_canon_affine_index_is_a_recurrence() {
    let offset = canon_of(&arith(ArithOp::Add, local(I), int(3))).expect("`i + 3` is affine");
    assert_eq!(offset, Poly::constant(3).expect("a small constant"));
}

#[test]
fn test_canon_product_of_two_moving_values_has_no_form() {
    assert!(canon_of(&arith(ArithOp::Mul, local(I), local(I))).is_none());
}

#[test]
fn test_canon_narrowing_cast_has_no_form() {
    let narrowed = expr(
        HirType::I32,
        HirExprKind::Cast(HirCastExpr {
            expr: Box::new(local(I)),
            kind: CastKind::IntTruncation,
            to: HirType::I32,
            narrowing_fit: Default::default(),
            signedness: Default::default(),
        }),
    );
    assert!(canon_of(&narrowed).is_none());
}

fn address_of(target: LocalId) -> HirExpr {
    expr(HirType::I64, HirExprKind::AddrOf(Box::new(local(target))))
}

fn store_through(target: HirLValue) -> HirExpr {
    expr(
        HirType::I64,
        HirExprKind::Assign(HirAssignExpr {
            target,
            value: Box::new(int(0)),
        }),
    )
}

/// The writes of the body below: a declaration, an assignment, a compound
/// assignment, a post-increment, a pre-decrement and an address-of.
const WRITES_IN_EVERY_FORM_BODY: u32 = 6;

/// Every way the language writes a local, once each, in one body.
#[test]
fn test_writes_to_counts_each_form_that_rebinds_or_hands_out_the_local() {
    let body = block(vec![
        decl(I, int(0)),
        stmt(assign(I, int(1))),
        stmt(add_assign(I, 2)),
        stmt(inc(I, IncDecOp::PostInc)),
        stmt(inc(I, IncDecOp::PreDec)),
        stmt(address_of(I)),
    ]);
    assert_eq!(
        counted::writes_in_block(I, &body, &[]),
        WRITES_IN_EVERY_FORM_BODY
    );
}

#[test]
fn test_writes_to_ignores_reads_other_locals_and_stores_through_the_local() {
    let through_deref = store_through(HirLValue::Deref(Box::new(local(I))));
    let body = block(vec![
        decl(N, int(0)),
        stmt(assign(N, local(I))),
        stmt(add_assign(N, 1)),
        stmt(address_of(N)),
        stmt(through_deref),
    ]);
    assert_eq!(counted::writes_in_block(I, &body, &[]), 0);
}

#[test]
fn test_writes_to_reaches_a_write_nested_in_a_value_and_in_the_header() {
    let nested = assign(N, assign(I, int(3)));
    let header = inc(I, IncDecOp::PostInc);
    let body = block(vec![stmt(nested)]);
    assert_eq!(counted::writes_in_block(I, &body, &[&header]), 2);
}
