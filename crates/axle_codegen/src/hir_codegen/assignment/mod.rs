//! Assignment family: `=`, compound (`+=`, …), inc/dec, AddrOf, Deref.
//!
//! Every `HirLValue` variant produces an LLVM pointer. `Field`
//! emits a struct-GEP against the user-type layout registered in
//! `type_mapper.user_type`; `Index` emits an array-or-pointer GEP
//! matching the rvalue path in `mem::index`.
//!
//! Split into focused sub-modules — see `lvalue.rs` for the
//! `HirLValue` → `PointerValue` resolver, `assign.rs` for `=` and
//! compound assignment (with their shared cache-refresh + arith
//! helpers), `inc_dec.rs` for the increment / decrement special
//! case. `addr_of` and `deref` stay here in `mod.rs` — they're
//! sibling memory ops that don't really belong in their own files
//! (`addr_of` is ~40 L, `deref` is ~10 L).

mod assign;
mod inc_dec;
mod lvalue;

pub(super) use assign::{assign, compound};
pub(super) use inc_dec::inc_dec;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, HirType};
use inkwell::values::BasicValueEnum;

pub(super) fn addr_of<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Anyone holding the resulting pointer can subsequently write
    // through it, invalidating any value the load cache had recorded
    // for the same local. Drop the whole cache rather than guess
    // who took which address.
    cg.clear_local_load_cache();
    // Only locals / params have a stable address today. `as_alloca`
    // fails loudly on `Direct` slots — taking the address of a
    // binding sema marked immutable is a bug that should surface
    // here rather than silently materialise an alloca.
    use axle_hir::HirExprKind;
    match &operand.kind {
        HirExprKind::Local(id) => cg
            .state
            .locals
            .get(&id.0)
            .ok_or_else(|| internal_err(msg::local_not_bound("addr_of", id.0)))?
            .as_alloca()
            .map(|p| p.into()),
        HirExprKind::Param(id) => cg
            .state
            .params
            .get(&id.0)
            .ok_or_else(|| internal_err(msg::param_not_bound("addr_of", id.0)))?
            .as_alloca()
            .map(|p| p.into()),
        _ => {
            // Fallback: evaluate the expression into a fresh alloca
            // and return its address. Not ideal semantically (no
            // stable identity across re-evaluations), but good enough
            // for `&literal` style constructs.
            let v = cg.lower_expr(operand)?;
            let ty = cg.type_mapper.map(&operand.ty)?;
            let tmp = cg.entry_alloca_init(ty, v, labels::LL_ADDROF_TMP)?;
            Ok(tmp.into())
        }
    }
}

pub(super) fn deref<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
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
    use axle_diagnostics::Span;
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
                    mutability: axle_common::Mutability::Mutable,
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
            kind: axle_hir::HirFunctionKind::Free,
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
                    mutability: axle_common::Mutability::Mutable,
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
            kind: axle_hir::HirFunctionKind::Free,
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
        use axle_common::OwnershipKind;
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
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![HirParameter {
                id: p_param,
                name: "p".into(),
                ty: HirType::HeapOwned(Box::new(HirType::User(point_id))),
                ownership: OwnershipKind::Borrowed,
                span: Span::dummy(),
                noalias: false,
                slot_class: axle_hir::SlotClass::default(),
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
                    mutability: axle_common::Mutability::Mutable,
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
            kind: axle_hir::HirFunctionKind::Free,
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

    /// `x = 7; let y = x;` in straight-line code must reuse the
    /// stored SSA value for `y` instead of emitting `store … x` +
    /// `load x`. Regression guard for the store-forwarding cache —
    /// at -O1+ mem2reg + GVN already produce this shape, but at -O0
    /// the unoptimised IR was paying the round-trip on every
    /// assignment-then-read pair.
    #[test]
    fn store_forward_skips_reload_in_same_block() {
        // fn f() : i32 { let x : i32 = 0; x = 7; return x; }
        let local = LocalId::new(0);
        let stmts = vec![
            HirStmt::new(
                HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                    local,
                    name: "x".into(),
                    ty: HirType::I32,
                    init: Some(int(0)),
                    mutability: axle_common::Mutability::Mutable,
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
            kind: axle_hir::HirFunctionKind::Free,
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
        let ir = m.print_to_string().to_string();
        // The init store still happens. After `x = 7`, the return
        // path should reuse the stored 7 directly — `ret i32 7` —
        // instead of going through a `load i32, ptr %x`.
        assert!(
            ir.contains("ret i32 7"),
            "store-forwarding should let the return reuse the stored SSA — IR was:\n{}",
            ir,
        );
    }
}
