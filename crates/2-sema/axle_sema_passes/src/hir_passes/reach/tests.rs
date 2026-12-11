//! The unemittable-body door on hand-built programs: which bodies it strips
//! and which it leaves, with the compile-and-run corpus as its front-end pair.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::ops::CmpOp;
use axle_hir_core::ty::{HirType, TupleShape};
use axle_hir_core::verdict::Reach;

use axle_hir::expr::{HirCmpBinary, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use super::drop_unemittable;

fn span() -> Span {
    Span::new(0, 1)
}

fn operand(id: u32, ty: &HirType) -> HirExpr {
    HirExpr::new(HirNodeId::new(id), span(), ty.clone(), HirExprKind::Error)
}

/// A body whose one statement compares two values of `ty` for equality.
fn comparing(name: &str, ty: &HirType, carried_body: bool) -> HirFunction {
    let comparison = HirExpr::new(
        HirNodeId::new(0),
        span(),
        HirType::Bool,
        HirExprKind::CmpBinary(HirCmpBinary {
            op: CmpOp::Eq,
            lhs: Box::new(operand(1, ty)),
            rhs: Box::new(operand(2, ty)),
            unified_ty: ty.clone(),
            signedness: Default::default(),
        }),
    );
    HirFunction {
        name: name.to_string(),
        carried_body,
        return_type: HirType::Bool,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(comparison), span())],
            span(),
        ),
        span: span(),
        ..Default::default()
    }
}

/// A value with no machine word to compare.
fn pair() -> HirType {
    HirType::Tuple(TupleShape::unlabelled(vec![HirType::I32, HirType::I32]))
}

fn pushed(program: &mut HirProgram, function: HirFunction) -> FunctionId {
    program.push_function(function)
}

#[test]
fn test_drop_unemittable_carried_body_comparing_a_wordless_value_becomes_a_declaration() {
    let mut program = HirProgram::new();
    let id = pushed(&mut program, comparing("equals", &pair(), true));

    drop_unemittable(&mut program);

    let function = program.function(id);
    assert_eq!(function.reach, Reach::Unreached);
    assert!(function.body.stmts.is_empty());
    assert_eq!(function.name, "equals");
    assert_eq!(function.return_type, HirType::Bool);
}

#[test]
fn test_drop_unemittable_carried_body_comparing_a_word_is_left_alone() {
    let mut program = HirProgram::new();
    let id = pushed(&mut program, comparing("equals", &HirType::I32, true));

    drop_unemittable(&mut program);

    let function = program.function(id);
    assert_eq!(function.reach, Reach::Reached);
    assert_eq!(function.body.stmts.len(), 1);
}

/// A user body is the blocking check's to refuse, never this door's to strip.
#[test]
fn test_drop_unemittable_user_body_is_left_alone() {
    let mut program = HirProgram::new();
    let id = pushed(&mut program, comparing("equals", &pair(), false));

    drop_unemittable(&mut program);

    assert_eq!(program.function(id).reach, Reach::Reached);
    assert_eq!(program.function(id).body.stmts.len(), 1);
}
