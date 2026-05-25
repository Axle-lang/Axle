//! Integration tests for arithmetic / comparison / logical /
//! bitwise / unary lowering. Each compiles a minimal
//! `HirProgram` via `compile_hir_to_module` and inspects the
//! produced LLVM IR for the expected op shape.

use super::super::compile_hir_to_module;
use axle_diagnostics::Span;
use axle_hir::{
    ArithOp, CmpOp, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt,
    HirStmtKind, HirType,
};
use inkwell::context::Context;

fn int_lit(v: i64) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(v),
    )
}

fn fn_with(name: &str, ret: HirType, stmts: Vec<HirStmt>) -> HirFunction {
    HirFunction {
        kind: axle_hir::HirFunctionKind::Free,
        id: axle_hir::FunctionId::new(0),
        name: name.into(),
        params: vec![],
        return_type: ret,
        body: HirBlock::new(stmts, Span::dummy()),
        throws: vec![],
        is_async: false,
        is_native: false,
        locals: vec![],
        span: Span::dummy(),
        fp_mode: axle_hir::FpMode::default(),
        may_throw: false,
        uses_arena: false,
        ctor_inits_all: false,
        effective_return_type: HirType::Unit,
        inline_hint: axle_hir::InlineHint::None,
        link_name: None,
    }
}

#[test]
fn arith_add_compiles() {
    let ctx = Context::create();
    let add = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::ArithBinary(axle_hir::HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(int_lit(2)),
            rhs: Box::new(int_lit(3)),
            unified_ty: HirType::I32,
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(add)), Span::dummy());
    let mut hir = HirProgram::new();
    hir.push_function(fn_with("f", HirType::I32, vec![ret]));
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
}

#[test]
fn cmp_less_than_compiles() {
    let ctx = Context::create();
    let cmp = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::CmpBinary(axle_hir::HirCmpBinary {
            op: CmpOp::Less,
            lhs: Box::new(int_lit(1)),
            rhs: Box::new(int_lit(2)),
            unified_ty: HirType::I32,
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(cmp)), Span::dummy());
    let mut hir = HirProgram::new();
    hir.push_function(fn_with("f", HirType::Bool, vec![ret]));
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
}

#[test]
fn bit_xor_compiles() {
    let ctx = Context::create();
    let xor = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::BitBinary(axle_hir::HirBitBinary {
            op: axle_hir::BitOp::Xor,
            lhs: Box::new(int_lit(0xff)),
            rhs: Box::new(int_lit(0x0f)),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(xor)), Span::dummy());
    let mut hir = HirProgram::new();
    hir.push_function(fn_with("f", HirType::I32, vec![ret]));
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
}

/// Regression: `i32 + i64 → i64` must produce an `sext` on the
/// LHS so both operands feed `build_int_add` at the same width.
/// Uses a parameter for the `i32` side so LLVM's constant folder
/// can't collapse the `sext` away.
#[test]
fn arith_i32_plus_i64_sign_extends_lhs() {
    use axle_hir::{HirParameter, ParamId};
    let ctx = Context::create();
    let lhs = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let rhs = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::IntLiteral(2),
    );
    let add = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::ArithBinary(axle_hir::HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I64,
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(add)), Span::dummy());
    let mut f = fn_with("add64", HirType::I64, vec![ret]);
    f.params.push(HirParameter {
        id: ParamId::new(0),
        name: "a".into(),
        ty: HirType::I32,
        ownership: axle_common::OwnershipKind::Borrowed,
        span: Span::dummy(),
        noalias: false,
        slot_class: axle_hir::SlotClass::default(),
        abi_attrs: axle_hir::ParamAbiAttrs::default(),
    });
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.print_to_string().to_string();
    assert!(
        ir.contains("sext"),
        "expected sext on i32 operand; IR was:\n{}",
        ir,
    );
}

/// `i32 + f64 → f64` must `sitofp` the integer operand so the
/// add is `fadd`, not a type-mismatched `add`. Parameter trick
/// same as above keeps the cast instruction out of the constant
/// folder's reach.
#[test]
fn arith_int_plus_float_converts_int_to_float() {
    use axle_hir::{HirParameter, ParamId};
    let ctx = Context::create();
    let lhs = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let rhs = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::F64,
        HirExprKind::FloatLiteral(1.5),
    );
    let add = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::F64,
        HirExprKind::ArithBinary(axle_hir::HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::F64,
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(add)), Span::dummy());
    let mut f = fn_with("addf", HirType::F64, vec![ret]);
    f.params.push(HirParameter {
        id: ParamId::new(0),
        name: "a".into(),
        ty: HirType::I32,
        ownership: axle_common::OwnershipKind::Borrowed,
        span: Span::dummy(),
        noalias: false,
        slot_class: axle_hir::SlotClass::default(),
        abi_attrs: axle_hir::ParamAbiAttrs::default(),
    });
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.print_to_string().to_string();
    assert!(
        ir.contains("sitofp"),
        "expected sitofp on the i32 operand; IR was:\n{}",
        ir,
    );
    assert!(
        ir.contains("fadd"),
        "expected fadd (not add) once the int is widened; IR was:\n{}",
        ir,
    );
}

#[test]
fn unary_neg_compiles() {
    let ctx = Context::create();
    let neg = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Unary(axle_hir::HirUnaryExpr {
            op: axle_hir::UnaryOp::Neg,
            operand: Box::new(int_lit(5)),
        }),
    );
    let ret = HirStmt::new(HirStmtKind::Return(Some(neg)), Span::dummy());
    let mut hir = HirProgram::new();
    hir.push_function(fn_with("f", HirType::I32, vec![ret]));
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
}
