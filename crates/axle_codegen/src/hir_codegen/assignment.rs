//! Assignment family: `=`, compound (`+=`, …), inc/dec, AddrOf, Deref.
//!
//! Every `HirLValue` variant produces an LLVM pointer. `Field`
//! emits a struct-GEP against the user-type layout registered in
//! `type_mapper.user_type`; `Index` emits an array-or-pointer GEP
//! matching the rvalue path in `mem::index`.

use super::HirCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::{ArithOp, HirExpr, HirLValue, HirType, IncDecOp};
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};

/// Resolve a `HirLValue` to its backing LLVM pointer.
pub(super) fn lvalue_ptr<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    lv: &HirLValue,
) -> Result<PointerValue<'ctx>, CodegenError> {
    match lv {
        HirLValue::Local(id) => {
            cg.locals
                .get(&id.0)
                .copied()
                .ok_or_else(|| CodegenError::Internal {
                    message: format!("lvalue Local({}) not bound", id.0),
                })
        }
        HirLValue::Param(id) => {
            cg.params
                .get(&id.0)
                .copied()
                .ok_or_else(|| CodegenError::Internal {
                    message: format!("lvalue Param({}) not bound", id.0),
                })
        }
        HirLValue::Deref(expr) => {
            let v = cg.lower_expr(expr)?;
            Ok(v.into_pointer_value())
        }
        HirLValue::Field {
            receiver,
            index,
            origin,
        } => field_lvalue_ptr(cg, receiver, *index, origin.0),
        HirLValue::Index { receiver, idx } => index_lvalue_ptr(cg, receiver, idx),
        HirLValue::Error => Err(CodegenError::Internal {
            message: "HirLValue::Error reached codegen — sema should have stopped compilation"
                .into(),
        }),
    }
}

/// GEP that addresses `receiver.field_{index}` as a writable
/// pointer. Mirrors the read-side pattern in `super::mem::field`
/// but stops at the GEP — the caller stores into the returned
/// pointer.
///
/// If the receiver is already a `PointerValue` (the common case
/// for class instances via `HirType::HeapOwned`), we GEP directly.
/// Otherwise we spill the by-value struct into a fresh alloca so
/// the GEP has a valid base pointer. The alloca write is
/// discarded at end of function, which mirrors the semantics of
/// mutating a non-reference struct literal: the write compiles
/// but has no observable effect. That's consistent with how the
/// legacy codegen treats the same pattern.
fn field_lvalue_ptr<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    index: u32,
    origin: u32,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let st = cg
        .type_mapper
        .user_type(origin)
        .ok_or_else(|| CodegenError::Internal {
            message: format!("struct layout for TypeId({}) missing", origin),
        })?;
    let recv_val = cg.lower_expr(receiver)?;
    let recv_ptr = cg.as_ptr_or_spill(recv_val, labels::LL_LV_RECV_TMP)?;
    cg.builder
        .build_struct_gep(st, recv_ptr, index, &labels::ll_field_lvalue_gep(index))
        .map_err(Into::into)
}

/// GEP for `receiver[idx] = …`. Mirrors `super::mem::index` up to
/// the load.
fn index_lvalue_ptr<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    idx: &HirExpr,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let recv_val = cg.lower_expr(receiver)?;
    let idx_val = cg.lower_expr(idx)?.into_int_value();
    let ptr: PointerValue<'ctx> = match recv_val {
        BasicValueEnum::PointerValue(p) => p,
        BasicValueEnum::ArrayValue(_) => {
            let ty = recv_val.get_type();
            let tmp = cg.builder.build_alloca(ty, labels::LL_LV_ARR_TMP)?;
            cg.builder.build_store(tmp, recv_val)?;
            tmp
        }
        _ => {
            return Err(CodegenError::Internal {
                message: "Index lvalue receiver is not an array or pointer".into(),
            })
        }
    };
    // HIR doesn't carry the element LLVM type at the lvalue site;
    // `receiver.ty` is either `Array { elem }` or `HeapOwned(elem)`.
    // Use the elem type for the GEP. The store will then reinterpret
    // the pointer as the assignment's value type (which should match).
    let elem_ty = match &receiver.ty {
        HirType::Array { elem, .. } => cg.type_mapper.map(elem)?,
        HirType::HeapOwned(inner) | HirType::HeapShared(inner) | HirType::Borrow(inner) => {
            cg.type_mapper.map(inner)?
        }
        other => {
            return Err(CodegenError::Internal {
                message: format!("Index lvalue over non-indexable type: {:?}", other),
            })
        }
    };
    let gep = unsafe {
        let zero = cg.context.i32_type().const_int(0, false);
        cg.builder
            .build_in_bounds_gep(elem_ty, ptr, &[zero, idx_val], labels::LL_LV_IDX)
            .or_else(|_| {
                cg.builder
                    .build_in_bounds_gep(elem_ty, ptr, &[idx_val], labels::LL_LV_IDX)
            })?
    };
    Ok(gep)
}

pub(super) fn assign<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    target: &HirLValue,
    value: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = lvalue_ptr(cg, target)?;
    let v = cg.lower_expr(value)?;
    cg.builder.build_store(ptr, v)?;
    Ok(v)
}

pub(super) fn compound<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    op: ArithOp,
    target: &HirLValue,
    value: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = lvalue_ptr(cg, target)?;
    let llvm_ty = cg.type_mapper.map(result_ty)?;
    let current = cg.builder.build_load(llvm_ty, ptr, labels::LL_CPD_LOAD)?;
    let rhs = cg.lower_expr(value)?;
    let combined = if matches!(result_ty, HirType::F32 | HirType::F64) {
        let b = &cg.builder;
        let l = current.into_float_value();
        let r = rhs.into_float_value();
        let out = match op {
            ArithOp::Add => b.build_float_add(l, r, labels::LL_CPD)?,
            ArithOp::Sub => b.build_float_sub(l, r, labels::LL_CPD)?,
            ArithOp::Mul => b.build_float_mul(l, r, labels::LL_CPD)?,
            ArithOp::Div => b.build_float_div(l, r, labels::LL_CPD)?,
            ArithOp::Mod => b.build_float_rem(l, r, labels::LL_CPD)?,
        };
        out.into()
    } else {
        let b = &cg.builder;
        let l = current.into_int_value();
        let r = rhs.into_int_value();
        let out: IntValue<'ctx> = match op {
            ArithOp::Add => b.build_int_add(l, r, labels::LL_CPD)?,
            ArithOp::Sub => b.build_int_sub(l, r, labels::LL_CPD)?,
            ArithOp::Mul => b.build_int_mul(l, r, labels::LL_CPD)?,
            ArithOp::Div => b.build_int_signed_div(l, r, labels::LL_CPD)?,
            ArithOp::Mod => b.build_int_signed_rem(l, r, labels::LL_CPD)?,
        };
        out.into()
    };
    cg.builder.build_store(ptr, combined)?;
    Ok(combined)
}

pub(super) fn inc_dec<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    target: &HirLValue,
    op: IncDecOp,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = lvalue_ptr(cg, target)?;
    let llvm_ty = cg.type_mapper.map(result_ty)?;
    let current = cg.builder.build_load(llvm_ty, ptr, labels::LL_ID_LOAD)?;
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
            IncDecOp::PreInc | IncDecOp::PostInc => b.build_float_add(l, r, labels::LL_ID)?,
            IncDecOp::PreDec | IncDecOp::PostDec => b.build_float_sub(l, r, labels::LL_ID)?,
        };
        out.into()
    } else {
        let b = &cg.builder;
        let l = current.into_int_value();
        let r: IntValue<'ctx> =
            <BasicValueEnum<'ctx> as Into<BasicValueEnum>>::into(one).into_int_value();
        let out = match op {
            IncDecOp::PreInc | IncDecOp::PostInc => b.build_int_add(l, r, labels::LL_ID)?,
            IncDecOp::PreDec | IncDecOp::PostDec => b.build_int_sub(l, r, labels::LL_ID)?,
        };
        out.into()
    };
    cg.builder.build_store(ptr, new_val)?;
    // Post-fix returns the old value, pre-fix the new one.
    Ok(match op {
        IncDecOp::PostInc | IncDecOp::PostDec => current,
        IncDecOp::PreInc | IncDecOp::PreDec => new_val,
    })
}

pub(super) fn addr_of<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    operand: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Only locals / params have a stable address today.
    use axle_hir::HirExprKind;
    match &operand.kind {
        HirExprKind::Local(id) => {
            cg.locals
                .get(&id.0)
                .copied()
                .map(|p| p.into())
                .ok_or_else(|| CodegenError::Internal {
                    message: format!("addr_of Local({}) not bound", id.0),
                })
        }
        HirExprKind::Param(id) => {
            cg.params
                .get(&id.0)
                .copied()
                .map(|p| p.into())
                .ok_or_else(|| CodegenError::Internal {
                    message: format!("addr_of Param({}) not bound", id.0),
                })
        }
        _ => {
            // Fallback: evaluate the expression into a fresh alloca
            // and return its address. Not ideal semantically (no
            // stable identity across re-evaluations), but good enough
            // for `&literal` style constructs.
            let v = cg.lower_expr(operand)?;
            let ty = cg.type_mapper.map(&operand.ty)?;
            let tmp = cg.builder.build_alloca(ty, labels::LL_ADDROF_TMP)?;
            cg.builder.build_store(tmp, v)?;
            Ok(tmp.into())
        }
    }
}

pub(super) fn deref<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    operand: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = cg.lower_expr(operand)?.into_pointer_value();
    let ty = cg.type_mapper.map(result_ty)?;
    cg.builder
        .build_load(ty, ptr, labels::LL_DEREF)
        .map_err(Into::into)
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
                HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                    local,
                    name: "x".into(),
                    ty: HirType::I32,
                    init: Some(int(0)),
                    mutability: axle_ast::Mutability::Mutable,
                }),
                Span::dummy(),
            ),
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Assign(axle_hir::HirAssignExpr {
                        target: HirLValue::Local(local),
                        value: Box::new(int(7)),
                    }),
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
                HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                    local,
                    name: "x".into(),
                    ty: HirType::I32,
                    init: Some(int(1)),
                    mutability: axle_ast::Mutability::Mutable,
                }),
                Span::dummy(),
            ),
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Compound(axle_hir::HirCompoundExpr {
                        op: ArithOp::Add,
                        target: HirLValue::Local(local),
                        value: Box::new(int(2)),
                    }),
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
    fn assign_to_field_of_heap_pointer_compiles() {
        // struct Point { x: i32 }; fn f(p : &Point) : void {
        //   p.x = 42;
        // }
        use axle_ast::OwnershipKind;
        use axle_hir::{HirField, HirParameter, HirTypeDef, ParamId, TypeId};
        let point_id = TypeId::new(0);
        let p_param = ParamId::new(0);
        let body = vec![HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Assign(axle_hir::HirAssignExpr {
                    target: HirLValue::Field {
                        receiver: Box::new(HirExpr::new(
                            HirNodeId::new(0),
                            Span::dummy(),
                            HirType::HeapOwned(Box::new(HirType::User(point_id))),
                            HirExprKind::Param(p_param),
                        )),
                        index: 0,
                        origin: point_id,
                    },
                    value: Box::new(int(42)),
                }),
            )),
            Span::dummy(),
        )];
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![HirParameter {
                id: p_param,
                name: "p".into(),
                ty: HirType::HeapOwned(Box::new(HirType::User(point_id))),
                ownership: OwnershipKind::Borrowed,
                span: Span::dummy(),
            }],
            return_type: HirType::Unit,
            body: HirBlock::new(body, Span::dummy()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        };
        let mut hir = HirProgram::new();
        hir.push_type(HirTypeDef::Struct {
            name: "Point".into(),
            fields: vec![HirField {
                name: "x".into(),
                ty: HirType::I32,
                span: Span::dummy(),
            }],
            implements: vec![],
        });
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
                HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                    local,
                    name: "x".into(),
                    ty: HirType::I32,
                    init: Some(int(0)),
                    mutability: axle_ast::Mutability::Mutable,
                }),
                Span::dummy(),
            ),
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::IncDec(axle_hir::HirIncDecExpr {
                        target: HirLValue::Local(local),
                        op: IncDecOp::PostInc,
                    }),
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
