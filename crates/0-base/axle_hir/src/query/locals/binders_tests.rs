//! Tests for the binder and choice queries of [`super`]: which arm of a choice
//! only fills a name, which name a block yields from outside, and which locals a
//! pattern or a `let` stores.

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::{HirType, ScalarSignedness};

use crate::expr::{HirAssignExpr, HirCastExpr, HirConditional, HirLValue, HirMatch};
use crate::pattern::HirPattern;
use crate::stmt::{HirForOfStmt, HirVariableDecl};

use super::*;

const NAME: LocalId = LocalId::new(1);
const OUTSIDE: LocalId = LocalId::new(2);
const BOUND_BY_ARM: LocalId = LocalId::new(3);
const FIRST_OF_PAIR: LocalId = LocalId::new(4);
const SECOND_OF_PAIR: LocalId = LocalId::new(5);
const WIDE: HirType = HirType::I64;
const NARROW: HirType = HirType::I32;
const LITERAL: i128 = 7;

fn sp() -> Span {
    Span::dummy()
}

fn expr(kind: HirExprKind, ty: HirType) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
}

fn read(local: LocalId) -> HirExpr {
    expr(HirExprKind::Local(local), NARROW)
}

fn literal() -> HirExpr {
    expr(HirExprKind::IntLiteral(LITERAL), NARROW)
}

fn declaration(local: LocalId, init: Option<HirExpr>) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            name: "declared".to_string(),
            ty: NARROW,
            init,
            mutability: Mutability::Mutable,
        }),
        sp(),
    )
}

/// `local = 7;` as a statement.
fn fill(local: LocalId) -> HirStmt {
    let store = HirExprKind::Assign(HirAssignExpr {
        target: HirLValue::Local(local),
        value: Box::new(literal()),
    });
    HirStmt::new(HirStmtKind::Expression(expr(store, NARROW)), sp())
}

/// `{ let name; name = 7; name }`: a block that only fills the name it yields.
fn filling_block(local: LocalId, ty: HirType) -> HirExpr {
    let block = HirBlock::with_result(
        vec![declaration(local, None), fill(local)],
        read(local),
        sp(),
    );
    expr(HirExprKind::Block(Box::new(block)), ty)
}

fn ternary(then_expr: HirExpr, else_expr: HirExpr, ty: HirType) -> HirExpr {
    let choice = HirConditional {
        cond: Box::new(expr(HirExprKind::BoolLiteral(true), HirType::Bool)),
        then_expr: Box::new(then_expr),
        else_expr: Box::new(else_expr),
    };
    expr(HirExprKind::Ternary(choice), ty)
}

fn matched(arms: Vec<HirMatchArm>, ty: HirType) -> HirExpr {
    let choice = HirMatch {
        scrutinee: Box::new(literal()),
        arms,
    };
    expr(HirExprKind::Match(choice), ty)
}

fn wildcard_arm(body: HirExpr) -> HirMatchArm {
    HirMatchArm {
        pattern: HirPattern::Wildcard,
        guard: None,
        body,
        span: sp(),
    }
}

fn cast_of(inner: HirExpr) -> HirExpr {
    expr(
        HirExprKind::Cast(HirCastExpr {
            signedness: ScalarSignedness::default(),
            expr: Box::new(inner),
            to: WIDE,
            kind: CastKind::Upcast,
            narrowing_fit: Default::default(),
        }),
        WIDE,
    )
}

/// `match 7 { BOUND_BY_ARM => BOUND_BY_ARM }` as a statement, which binds the
/// name for its arm only.
fn arm_binding_statement() -> HirStmt {
    let arm = HirMatchArm {
        pattern: HirPattern::Binding(BOUND_BY_ARM),
        guard: None,
        body: read(BOUND_BY_ARM),
        span: sp(),
    };
    HirStmt::new(HirStmtKind::Expression(matched(vec![arm], NARROW)), sp())
}

fn block_of(stmts: Vec<HirStmt>, result: HirExpr) -> HirBlock {
    HirBlock::with_result(stmts, result, sp())
}

#[test]
fn test_only_fills_a_name_of_a_block_that_only_fills_is_true() {
    assert!(filling_block(NAME, NARROW).only_fills_a_name());
}

/// A declaration with a value already in it is a name somebody else filled.
#[test]
fn test_only_fills_a_name_refuses_a_name_that_starts_with_a_value() {
    let stmts = vec![declaration(NAME, Some(literal())), fill(NAME)];
    let block = block_of(stmts, read(NAME));
    let value = expr(HirExprKind::Block(Box::new(block)), NARROW);
    assert!(!value.only_fills_a_name());
}

#[test]
fn test_only_fills_a_name_of_a_plain_name_is_false() {
    assert!(!read(NAME).only_fills_a_name());
}

#[test]
fn test_fills_a_name_in_an_arm_of_a_choice_with_a_filling_arm_is_true() {
    let choice = ternary(filling_block(NAME, NARROW), literal(), NARROW);
    assert!(choice.fills_a_name_in_an_arm());
}

#[test]
fn test_fills_a_name_in_an_arm_two_choices_down_is_true() {
    let inner = ternary(literal(), filling_block(NAME, NARROW), NARROW);
    let outer = ternary(literal(), inner, NARROW);
    assert!(outer.fills_a_name_in_an_arm());
}

#[test]
fn test_fills_a_name_in_an_arm_of_a_match_arm_is_true() {
    let choice = matched(vec![wildcard_arm(filling_block(NAME, NARROW))], NARROW);
    assert!(choice.fills_a_name_in_an_arm());
}

/// An arm that fills a name at another type does not join the choice's value.
#[test]
fn test_fills_a_name_in_an_arm_refuses_an_arm_of_another_type() {
    let choice = ternary(filling_block(NAME, WIDE), literal(), NARROW);
    assert!(!choice.fills_a_name_in_an_arm());
}

#[test]
fn test_fills_a_name_in_an_arm_of_no_filling_arm_is_false() {
    let choice = ternary(literal(), read(OUTSIDE), NARROW);
    assert!(!choice.fills_a_name_in_an_arm());
}

/// A block is not a choice: with no arm of its own, it has no arm that fills.
#[test]
fn test_fills_a_name_in_an_arm_of_a_block_itself_is_false() {
    assert!(!filling_block(NAME, NARROW).fills_a_name_in_an_arm());
}

#[test]
fn test_yields_a_name_from_outside_under_a_cast_is_true() {
    let block = block_of(vec![declaration(NAME, None)], cast_of(read(OUTSIDE)));
    assert!(block.yields_a_name_from_outside());
}

/// A name a match arm binds is bound within the block, not from outside.
#[test]
fn test_yields_a_name_from_outside_refuses_a_name_an_arm_binds() {
    let block = block_of(vec![arm_binding_statement()], read(BOUND_BY_ARM));
    assert!(!block.yields_a_name_from_outside());
}

#[test]
fn test_locals_bound_by_patterns_of_a_destructuring_loop_binds_every_name() {
    let pattern = HirForPattern::Destructure(vec![FIRST_OF_PAIR, SECOND_OF_PAIR]);
    let looped = HirStmt::new(
        HirStmtKind::ForOf(HirForOfStmt {
            pattern,
            iterable: literal(),
            body: HirBlock::new(Vec::new(), sp()),
            bounds_prechecks: Vec::new(),
            has_outer_continue: false,
            meta: Default::default(),
        }),
        sp(),
    );
    let body = HirBlock::new(vec![looped], sp());
    assert_eq!(
        body.locals_bound_by_patterns(),
        HashSet::from([FIRST_OF_PAIR, SECOND_OF_PAIR])
    );
}

#[test]
fn test_for_pattern_locals_of_a_single_name_is_that_name() {
    let pattern = HirForPattern::Identifier(NAME);
    assert_eq!(pattern.locals(), &[NAME]);
}

#[test]
fn test_for_pattern_locals_of_a_destructure_is_every_name_in_source_order() {
    let pattern = HirForPattern::Destructure(vec![SECOND_OF_PAIR, FIRST_OF_PAIR]);
    assert_eq!(pattern.locals(), &[SECOND_OF_PAIR, FIRST_OF_PAIR]);
}

/// A `let` inside a choice's arm is declared within the expression at any depth.
#[test]
fn test_locals_declared_within_an_expression_sees_a_let_inside_an_arm() {
    let arm = filling_block(NAME, NARROW);
    let value = ternary(arm, literal(), NARROW);
    assert_eq!(value.locals_declared_within(), HashSet::from([NAME]));
}

/// A `let` whose initialiser holds a block declares the inner name too.
#[test]
fn test_locals_bound_within_a_let_initialiser_counts_the_inner_let() {
    let inner = expr(
        HirExprKind::Block(Box::new(block_of(
            vec![declaration(OUTSIDE, None)],
            literal(),
        ))),
        NARROW,
    );
    let body = block_of(vec![declaration(NAME, Some(inner))], literal());
    assert_eq!(body.locals_bound_within(), HashSet::from([NAME, OUTSIDE]));
}

#[test]
fn test_locals_bound_within_of_a_block_with_an_assignment_only_is_empty() {
    let body = block_of(vec![fill(NAME)], read(NAME));
    assert!(body.locals_bound_within().is_empty());
}
