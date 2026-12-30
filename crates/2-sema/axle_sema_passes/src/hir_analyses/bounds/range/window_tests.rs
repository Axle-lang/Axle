//! The window proof end to end on hand-built bodies: which guards, remainders
//! and slot reads let [`prove_windows`] withdraw the store check of a bounded
//! slot, and which leave it for the contract check.
//!
//! Each case is one function over a parameter `x : i32` (parameter 0) and one
//! bounded local (local 0, `i32<0..28>`), whose body stores `x`, or a value built
//! from it, into the local. The verdict read back is the list of window checks the
//! body still holds.

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::ops::{ArithOp, CastKind, CmpOp, LogicOp};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::{BoundedWindow, HirType, ScalarSignedness};

use axle_hir::expr::{
    HirArithBinary, HirAssignExpr, HirCastExpr, HirCmpBinary, HirExpr, HirExprKind, HirFieldExpr,
    HirLValue, HirLogicBinary,
};
use axle_hir::program::{HirField, HirFunction, HirLocal, HirParameter, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirIfStmt, HirStmt, HirStmtKind, HirVariableDecl};

use super::prove_windows;

const WINDOW_LOW: i128 = 0;
const WINDOW_HIGH: i128 = 27;
const PAST_THE_WINDOW: i128 = 28;
const WIDER_WINDOW_HIGH: i128 = 40;
const X: ParamId = ParamId::new(0);
const SLOT: LocalId = LocalId::new(0);

fn slot_type() -> HirType {
    HirType::bounded(
        HirType::I32,
        BoundedWindow {
            lo: WINDOW_LOW,
            hi: WINDOW_HIGH,
        },
    )
}

fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::FIRST, Span::dummy(), ty, kind)
}

fn int(value: i128) -> HirExpr {
    node(HirType::I32, HirExprKind::IntLiteral(value))
}

fn x() -> HirExpr {
    node(HirType::I32, HirExprKind::Param(X))
}

fn compare(op: CmpOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    node(
        HirType::Bool,
        HirExprKind::CmpBinary(HirCmpBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I32,
            signedness: ScalarSignedness::Signed,
        }),
    )
}

fn logic(op: LogicOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    node(
        HirType::Bool,
        HirExprKind::LogicBinary(HirLogicBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        }),
    )
}

/// `x >= 0 && x < 28`.
fn inside_the_window() -> HirExpr {
    logic(
        LogicOp::And,
        compare(CmpOp::GreaterEq, x(), int(WINDOW_LOW)),
        compare(CmpOp::Less, x(), int(PAST_THE_WINDOW)),
    )
}

/// `x < 0 || x >= 28`.
fn outside_the_window() -> HirExpr {
    logic(
        LogicOp::Or,
        compare(CmpOp::Less, x(), int(WINDOW_LOW)),
        compare(CmpOp::GreaterEq, x(), int(PAST_THE_WINDOW)),
    )
}

/// `value` stored into the bounded local through the window check lowering builds.
fn stored(value: HirExpr) -> HirStmt {
    let slot = slot_type();
    let check = node(
        slot.clone(),
        HirExprKind::Cast(HirCastExpr {
            expr: Box::new(value),
            to: slot.clone(),
            kind: CastKind::CheckedIntNarrowing,
            narrowing_fit: Default::default(),
            signedness: ScalarSignedness::Signed,
        }),
    );
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: SLOT,
            name: "a".into(),
            ty: slot,
            init: Some(check),
            mutability: Mutability::Mutable,
        }),
        Span::dummy(),
    )
}

fn give_back(value: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Return(Some(value)), Span::dummy())
}

fn block(stmts: Vec<HirStmt>) -> HirBlock {
    HirBlock::new(stmts, Span::dummy())
}

fn when(condition: HirExpr, then: Vec<HirStmt>) -> HirStmt {
    HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition,
            then_block: block(then),
            else_arm: None,
        }),
        Span::dummy(),
    )
}

/// The window checks the body of a function with `x : i32` and `params` still
/// holds after the proof.
fn checks_left_with(params: Vec<HirParameter>, body: Vec<HirStmt>) -> usize {
    let f = HirFunction {
        name: "f".into(),
        params,
        locals: vec![HirLocal {
            id: SLOT,
            ty: slot_type(),
            ..Default::default()
        }],
        return_type: HirType::I32,
        body: block(body),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut program = HirProgram::new();
    program.push_function(f);
    prove_windows(&mut program);
    program.functions[0].window_checks().len()
}

fn plain_x() -> HirParameter {
    HirParameter {
        id: X,
        name: "x".into(),
        ty: HirType::I32,
        ..Default::default()
    }
}

fn checks_left(body: Vec<HirStmt>) -> usize {
    checks_left_with(vec![plain_x()], body)
}

#[test]
fn test_prove_windows_unknown_parameter_keeps_the_check() {
    assert_eq!(checks_left(vec![stored(x())]), 1);
}

#[test]
fn test_prove_windows_conjunction_guard_withdraws_the_check() {
    let body = vec![when(inside_the_window(), vec![stored(x())])];
    assert_eq!(checks_left(body), 0);
}

#[test]
fn test_prove_windows_half_a_guard_keeps_the_check() {
    let half = compare(CmpOp::GreaterEq, x(), int(WINDOW_LOW));
    assert_eq!(checks_left(vec![when(half, vec![stored(x())])]), 1);
}

#[test]
fn test_prove_windows_early_return_guard_withdraws_the_check() {
    let body = vec![
        when(outside_the_window(), vec![give_back(int(0))]),
        stored(x()),
    ];
    assert_eq!(checks_left(body), 0);
}

#[test]
fn test_prove_windows_guard_that_falls_through_keeps_the_check() {
    // The arm does not leave, so the statement after the `if` is reached with
    // `x` unconstrained.
    let silent = HirStmt::new(HirStmtKind::Expression(int(0)), Span::dummy());
    let body = vec![when(outside_the_window(), vec![silent]), stored(x())];
    assert_eq!(checks_left(body), 1);
}

#[test]
fn test_prove_windows_remainder_of_a_non_negative_value_withdraws_the_check() {
    let remainder = node(
        HirType::I32,
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op: ArithOp::Mod,
            lhs: Box::new(x()),
            rhs: Box::new(int(PAST_THE_WINDOW)),
            unified_ty: HirType::I32,
            signedness: ScalarSignedness::Signed,
            exactness: Default::default(),
        }),
    );
    let non_negative = compare(CmpOp::GreaterEq, x(), int(WINDOW_LOW));
    let body = vec![when(non_negative, vec![stored(remainder)])];
    assert_eq!(checks_left(body), 0);
}

#[test]
fn test_prove_windows_remainder_of_an_unknown_value_keeps_the_check() {
    let remainder = node(
        HirType::I32,
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op: ArithOp::Mod,
            lhs: Box::new(x()),
            rhs: Box::new(int(PAST_THE_WINDOW)),
            unified_ty: HirType::I32,
            signedness: ScalarSignedness::Signed,
            exactness: Default::default(),
        }),
    );
    assert_eq!(checks_left(vec![stored(remainder)]), 1);
}

#[test]
fn test_prove_windows_bounded_parameter_read_withdraws_the_check() {
    let bounded_x = HirParameter {
        ty: slot_type(),
        ..plain_x()
    };
    assert_eq!(checks_left_with(vec![bounded_x], vec![stored(x())]), 0);
}

#[test]
fn test_prove_windows_bounded_local_read_withdraws_the_check() {
    // The local is never assigned in this body; its type alone says where it is.
    let read = node(HirType::I32, HirExprKind::Local(SLOT));
    assert_eq!(checks_left(vec![stored(read)]), 0);
}

#[test]
fn test_prove_windows_parameter_the_body_writes_is_not_narrowed_by_a_guard() {
    // After `x = 100` the guard's bound says nothing about `x`.
    let write = HirStmt::new(
        HirStmtKind::Expression(node(
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Param(X),
                value: Box::new(int(100)),
            }),
        )),
        Span::dummy(),
    );
    let body = vec![when(inside_the_window(), vec![write, stored(x())])];
    assert_eq!(checks_left(body), 1);
}

const RECORD_LOCAL: LocalId = LocalId::new(1);

/// The window checks left when the bounded local is stored the value of field 0
/// of a record whose field is typed `field_ty`.
fn checks_left_reading_a_field(field_ty: HirType) -> usize {
    let mut program = HirProgram::new();
    let origin = program.push_type(HirTypeDef::Struct {
        name: "Cell".into(),
        fields: vec![HirField {
            name: "v".into(),
            ty: field_ty,
            span: Span::dummy(),
            visibility: Visibility::Public,
        }],
        traits: Vec::new(),
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: Span::dummy(),
    });
    let record = node(HirType::I32, HirExprKind::Local(RECORD_LOCAL));
    let read = node(
        HirType::I32,
        HirExprKind::Field(HirFieldExpr::new(
            Box::new(record),
            FieldIndex::new(0),
            origin,
        )),
    );
    program.push_function(HirFunction {
        name: "f".into(),
        locals: vec![HirLocal {
            id: SLOT,
            ty: slot_type(),
            ..Default::default()
        }],
        return_type: HirType::I32,
        body: block(vec![stored(read)]),
        span: Span::dummy(),
        ..Default::default()
    });
    prove_windows(&mut program);
    program.functions[0].window_checks().len()
}

#[test]
fn test_prove_windows_bounded_field_read_inside_the_slot_withdraws_the_check() {
    assert_eq!(checks_left_reading_a_field(slot_type()), 0);
}

#[test]
fn test_prove_windows_bounded_field_read_wider_than_the_slot_keeps_the_check() {
    let wider = HirType::bounded(
        HirType::I32,
        BoundedWindow {
            lo: WINDOW_LOW,
            hi: WIDER_WINDOW_HIGH,
        },
    );
    assert_eq!(checks_left_reading_a_field(wider), 1);
}

#[test]
fn test_prove_windows_plain_field_read_keeps_the_check() {
    assert_eq!(checks_left_reading_a_field(HirType::I32), 1);
}

#[test]
fn test_prove_windows_leaves_a_program_without_a_bounded_slot_untouched() {
    let f = HirFunction {
        name: "f".into(),
        params: vec![plain_x()],
        return_type: HirType::I32,
        body: block(vec![give_back(x())]),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut program = HirProgram::new();
    program.push_function(f);
    prove_windows(&mut program);
    assert!(program.functions[0].window_checks().is_empty());
}
