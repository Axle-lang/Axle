//! A parameter is counted per run of the body: the paths that exclude each other
//! count once between them, and what may run again counts twice.

use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, ParamId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirConditional, HirExpr, HirExprKind, HirMatch, HirMatchArm};
use axle_hir::pattern::HirPattern;
use axle_hir::program::{HirFunction, HirParameter};
use axle_hir::stmt::{
    HirBlock, HirElse, HirIfStmt, HirLoopMeta, HirStmt, HirStmtKind, HirWhileStmt,
};

use super::SoleUseParams;

const GIVEN: ParamId = ParamId::new(0);

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
}

fn given() -> HirExpr {
    expr(HirExprKind::Param(GIVEN))
}

fn number() -> HirExpr {
    expr(HirExprKind::IntLiteral(0))
}

fn stmt(kind: HirStmtKind) -> HirStmt {
    HirStmt::new(kind, Span::dummy())
}

fn names(value: HirExpr) -> HirStmt {
    stmt(HirStmtKind::Expression(value))
}

fn block(stmts: Vec<HirStmt>) -> HirBlock {
    HirBlock::new(stmts, Span::dummy())
}

fn when(condition: HirExpr, then: Vec<HirStmt>, otherwise: Option<HirElse>) -> HirStmt {
    stmt(HirStmtKind::If(HirIfStmt {
        condition,
        then_block: block(then),
        else_arm: otherwise,
    }))
}

fn otherwise(stmts: Vec<HirStmt>) -> Option<HirElse> {
    Some(HirElse::Block(block(stmts)))
}

fn arm(guard: Option<HirExpr>, body: HirExpr) -> HirMatchArm {
    HirMatchArm {
        pattern: HirPattern::Wildcard,
        guard,
        body,
        span: Span::dummy(),
    }
}

fn select(scrutinee: HirExpr, arms: Vec<HirMatchArm>) -> HirStmt {
    names(expr(HirExprKind::Match(HirMatch {
        scrutinee: Box::new(scrutinee),
        arms,
    })))
}

/// Whether `own GIVEN` can be moved into a place by a body made of `stmts`.
fn is_sole_use(stmts: Vec<HirStmt>) -> bool {
    let function = HirFunction {
        params: vec![HirParameter {
            id: GIVEN,
            ownership: OwnershipKind::Owned,
            ..HirParameter::default()
        }],
        body: block(stmts),
        ..HirFunction::default()
    };
    SoleUseParams::owned(&function).ids().contains(&GIVEN)
}

#[test]
fn test_sole_use_params_named_once_qualifies_and_twice_does_not() {
    assert!(is_sole_use(vec![names(given())]));
    assert!(!is_sole_use(vec![names(given()), names(given())]));
    assert!(!is_sole_use(vec![names(number())]));
}

#[test]
fn test_sole_use_params_named_on_each_branch_of_an_if_qualifies() {
    let both = when(
        number(),
        vec![names(given())],
        otherwise(vec![names(given())]),
    );
    assert!(is_sole_use(vec![both]));
}

#[test]
fn test_sole_use_params_named_along_an_else_if_chain_qualifies() {
    let last = when(
        number(),
        vec![names(given())],
        otherwise(vec![names(given())]),
    );
    let chain = when(
        number(),
        vec![names(given())],
        Some(HirElse::ElseIf(Box::new(last))),
    );
    assert!(is_sole_use(vec![chain]));
}

#[test]
fn test_sole_use_params_named_around_a_branch_does_not_qualify() {
    let branch = || {
        when(
            number(),
            vec![names(given())],
            otherwise(vec![names(given())]),
        )
    };
    assert!(!is_sole_use(vec![branch(), names(given())]));
    assert!(!is_sole_use(vec![names(given()), branch()]));
    assert!(!is_sole_use(vec![branch(), branch()]));
    assert!(!is_sole_use(vec![when(
        given(),
        vec![names(given())],
        None
    )]));
}

/// One branch names it twice: the other cannot hide it.
#[test]
fn test_sole_use_params_named_twice_on_one_branch_does_not_qualify() {
    let uneven = when(
        number(),
        vec![names(given()), names(given())],
        otherwise(vec![names(given())]),
    );
    assert!(!is_sole_use(vec![uneven]));
}

#[test]
fn test_sole_use_params_named_by_each_arm_of_a_choice_qualifies() {
    let ternary = names(expr(HirExprKind::Ternary(HirConditional {
        cond: Box::new(number()),
        then_expr: Box::new(given()),
        else_expr: Box::new(given()),
    })));
    assert!(is_sole_use(vec![ternary]));
    let arms = vec![arm(None, given()), arm(Some(number()), given())];
    assert!(is_sole_use(vec![select(number(), arms)]));
}

/// A guard that answers no runs before the arm that is taken.
#[test]
fn test_sole_use_params_named_by_a_guard_and_a_later_arm_does_not_qualify() {
    let arms = vec![arm(Some(given()), number()), arm(None, given())];
    assert!(!is_sole_use(vec![select(number(), arms)]));
    let scrutinised = vec![arm(None, given())];
    assert!(!is_sole_use(vec![select(given(), scrutinised)]));
}

/// Two turns of the loop take the two branches.
#[test]
fn test_sole_use_params_named_in_a_loop_does_not_qualify() {
    let turn = |stmts| {
        stmt(HirStmtKind::While(HirWhileStmt {
            condition: number(),
            body: block(stmts),
            bounds_prechecks: Vec::new(),
            meta: HirLoopMeta::default(),
        }))
    };
    assert!(!is_sole_use(vec![turn(vec![names(given())])]));
    let either = when(
        number(),
        vec![names(given())],
        otherwise(vec![names(given())]),
    );
    assert!(!is_sole_use(vec![turn(vec![either])]));
}
