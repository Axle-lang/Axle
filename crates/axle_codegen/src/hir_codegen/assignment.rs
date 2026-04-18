//! Assignment family: `=`, compound (`+=`, …), inc/dec, AddrOf, Deref.
//!
//! Field/Index/Deref lvalues need struct layouts and pointer
//! element types wired through — supported here only for
//! Local/Param targets today. Struct-layout-dependent lvalues land
//! in a later commit alongside `HirExprKind::Field` / `Index`.

use super::HirCodegen;
use crate::error::CodegenError;
use axle_hir::{ArithOp, HirExpr, HirLValue, HirType, IncDecOp};
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};

fn llvm_err(e: inkwell::builder::BuilderError) -> CodegenError {
    CodegenError::LlvmError {
        message: e.to_string(),
    }
}

/// Resolve a `HirLValue` to its backing LLVM pointer. Returns an
/// error for variants that aren't supported yet.
pub(super) fn lvalue_ptr<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    lv: &HirLValue,
) -> Result<PointerValue<'ctx>, CodegenError> {
    match lv {
        HirLValue::Local(id) => cg.locals.get(&id.0).copied().ok_or_else(|| {
            CodegenError::Internal {
                message: format!("lvalue Local({}) not bound", id.0),
            }
        }),
        HirLValue::Param(id) => cg.params.get(&id.0).copied().ok_or_else(|| {
            CodegenError::Internal {
                message: format!("lvalue Param({}) not bound", id.0),
            }
        }),
        HirLValue::Deref(expr) => {
            let v = super::expr::lower(cg, expr)?;
            Ok(v.into_pointer_value())
        }
        other => Err(CodegenError::Internal {
            message: format!(
                "hir_codegen: lvalue variant not yet implemented ({:?})",
                std::mem::discriminant(other)
            ),
        }),
    }
}

pub(super) fn assign<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    target: &HirLValue,
    value: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = lvalue_ptr(cg, target)?;
    let v = super::expr::lower(cg, value)?;
    cg.builder.build_store(ptr, v).map_err(llvm_err)?;
    Ok(v)
}

pub(super) fn compound<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    op: ArithOp,
    target: &HirLValue,
    value: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = lvalue_ptr(cg, target)?;
    let llvm_ty = cg.type_mapper.map(result_ty)?;
    let current = cg
        .builder
        .build_load(llvm_ty, ptr, "cpd.load")
        .map_err(llvm_err)?;
    let rhs = super::expr::lower(cg, value)?;
    let combined = if matches!(result_ty, HirType::F32 | HirType::F64) {
        let b = &cg.builder;
        let l = current.into_float_value();
        let r = rhs.into_float_value();
        let out = match op {
            ArithOp::Add => b.build_float_add(l, r, "cpd").map_err(llvm_err)?,
            ArithOp::Sub => b.build_float_sub(l, r, "cpd").map_err(llvm_err)?,
            ArithOp::Mul => b.build_float_mul(l, r, "cpd").map_err(llvm_err)?,
            ArithOp::Div => b.build_float_div(l, r, "cpd").map_err(llvm_err)?,
            ArithOp::Mod => b.build_float_rem(l, r, "cpd").map_err(llvm_err)?,
        };
        out.into()
    } else {
        let b = &cg.builder;
        let l = current.into_int_value();
        let r = rhs.into_int_value();
        let out: IntValue<'ctx> = match op {
            ArithOp::Add => b.build_int_add(l, r, "cpd").map_err(llvm_err)?,
            ArithOp::Sub => b.build_int_sub(l, r, "cpd").map_err(llvm_err)?,
            ArithOp::Mul => b.build_int_mul(l, r, "cpd").map_err(llvm_err)?,
            ArithOp::Div => b.build_int_signed_div(l, r, "cpd").map_err(llvm_err)?,
            ArithOp::Mod => b.build_int_signed_rem(l, r, "cpd").map_err(llvm_err)?,
        };
        out.into()
    };
    cg.builder.build_store(ptr, combined).map_err(llvm_err)?;
    Ok(combined)
}

pub(super) fn inc_dec<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    target: &HirLValue,
    op: IncDecOp,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = lvalue_ptr(cg, target)?;
    let llvm_ty = cg.type_mapper.map(result_ty)?;
    let current = cg
        .builder
        .build_load(llvm_ty, ptr, "id.load")
        .map_err(llvm_err)?;
    let one = match llvm_ty {
        inkwell::types::BasicTypeEnum::IntType(it) => it.const_int(1, true).into(),
        inkwell::types::BasicTypeEnum::FloatType(ft) => ft.const_float(1.0).into(),
        _ => {
            return Err(CodegenError::Internal {
                message: "inc/dec on non-numeric lvalue".into(),
            })
        }
    };
    let new_val: BasicValueEnum<'ctx> = if matches!(result_ty, HirType::F32 | HirType::F64) {
        let b = &cg.builder;
        let l = current.into_float_value();
        let r: inkwell::values::FloatValue<'ctx> =
            <BasicValueEnum<'ctx> as Into<BasicValueEnum>>::into(one).into_float_value();
        let out = match op {
            IncDecOp::PreInc | IncDecOp::PostInc => b.build_float_add(l, r, "id").map_err(llvm_err)?,
            IncDecOp::PreDec | IncDecOp::PostDec => b.build_float_sub(l, r, "id").map_err(llvm_err)?,
        };
        out.into()
    } else {
        let b = &cg.builder;
        let l = current.into_int_value();
        let r: IntValue<'ctx> =
            <BasicValueEnum<'ctx> as Into<BasicValueEnum>>::into(one).into_int_value();
        let out = match op {
            IncDecOp::PreInc | IncDecOp::PostInc => b.build_int_add(l, r, "id").map_err(llvm_err)?,
            IncDecOp::PreDec | IncDecOp::PostDec => b.build_int_sub(l, r, "id").map_err(llvm_err)?,
        };
        out.into()
    };
    cg.builder.build_store(ptr, new_val).map_err(llvm_err)?;
    // Post-fix returns the old value, pre-fix the new one.
    Ok(match op {
        IncDecOp::PostInc | IncDecOp::PostDec => current,
        IncDecOp::PreInc | IncDecOp::PreDec => new_val,
    })
}

pub(super) fn addr_of<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    operand: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Only locals / params have a stable address today.
    use axle_hir::HirExprKind;
    match &operand.kind {
        HirExprKind::Local(id) => cg
            .locals
            .get(&id.0)
            .copied()
            .map(|p| p.into())
            .ok_or_else(|| CodegenError::Internal {
                message: format!("addr_of Local({}) not bound", id.0),
            }),
        HirExprKind::Param(id) => cg
            .params
            .get(&id.0)
            .copied()
            .map(|p| p.into())
            .ok_or_else(|| CodegenError::Internal {
                message: format!("addr_of Param({}) not bound", id.0),
            }),
        _ => {
            // Fallback: evaluate the expression into a fresh alloca
            // and return its address. Not ideal semantically (no
            // stable identity across re-evaluations), but good enough
            // for `&literal` style constructs.
            let v = super::expr::lower(cg, operand)?;
            let ty = cg.type_mapper.map(&operand.ty)?;
            let tmp = cg
                .builder
                .build_alloca(ty, "addrof.tmp")
                .map_err(llvm_err)?;
            cg.builder.build_store(tmp, v).map_err(llvm_err)?;
            Ok(tmp.into())
        }
    }
}

pub(super) fn deref<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    operand: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = super::expr::lower(cg, operand)?.into_pointer_value();
    let ty = cg.type_mapper.map(result_ty)?;
    cg.builder
        .build_load(ty, ptr, "deref")
        .map_err(llvm_err)
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::Span;
    use axle_hir::{
        ArithOp, FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirLValue, HirNodeId,
        HirProgram, HirStmt, HirStmtKind, HirType, IncDecOp, LocalId,
    };
    use inkwell::context::Context;

    fn int(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    #[test]
    fn assign_to_local_compiles() {
        // fn f() : i32 { let x : i32 = 0; x = 7; return x; }
        let local = LocalId::new(0);
        let stmts = vec![
            HirStmt::new(
                HirStmtKind::VariableDecl {
                    local,
                    name: "x".into(),
                    ty: HirType::I32,
                    init: Some(int(0)),
                    mutability: axle_ast::Mutability::Mutable,
                },
                Span::dummy(),
            ),
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Assign {
                        target: HirLValue::Local(local),
                        value: Box::new(int(7)),
                    },
                )),
                Span::dummy(),
            ),
            HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Local(local),
                ))),
                Span::dummy(),
            ),
        ];
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::I32,
            body: HirBlock::new(stmts, Span::dummy()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }

    #[test]
    fn compound_add_assign_compiles() {
        // fn f() : i32 { let x : i32 = 1; x += 2; return x; }
        let local = LocalId::new(0);
        let stmts = vec![
            HirStmt::new(
                HirStmtKind::VariableDecl {
                    local,
                    name: "x".into(),
                    ty: HirType::I32,
                    init: Some(int(1)),
                    mutability: axle_ast::Mutability::Mutable,
                },
                Span::dummy(),
            ),
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Compound {
                        op: ArithOp::Add,
                        target: HirLValue::Local(local),
                        value: Box::new(int(2)),
                    },
                )),
                Span::dummy(),
            ),
            HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Local(local),
                ))),
                Span::dummy(),
            ),
        ];
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::I32,
            body: HirBlock::new(stmts, Span::dummy()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }

    #[test]
    fn post_inc_compiles() {
        // fn f() : i32 { let x : i32 = 0; x++; return x; }
        let local = LocalId::new(0);
        let stmts = vec![
            HirStmt::new(
                HirStmtKind::VariableDecl {
                    local,
                    name: "x".into(),
                    ty: HirType::I32,
                    init: Some(int(0)),
                    mutability: axle_ast::Mutability::Mutable,
                },
                Span::dummy(),
            ),
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::IncDec {
                        target: HirLValue::Local(local),
                        op: IncDecOp::PostInc,
                    },
                )),
                Span::dummy(),
            ),
            HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Local(local),
                ))),
                Span::dummy(),
            ),
        ];
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::I32,
            body: HirBlock::new(stmts, Span::dummy()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }
}
