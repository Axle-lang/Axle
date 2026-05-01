//! Assignment family: `=`, compound (`+=`, …), inc/dec, AddrOf, Deref.
//!
//! Every `HirLValue` variant produces an LLVM pointer. `Field`
//! emits a struct-GEP against the user-type layout registered in
//! `type_mapper.user_type`; `Index` emits an array-or-pointer GEP
//! matching the rvalue path in `mem::index`.

use super::numeric::coerce_numeric;
use super::{HeapPtrSlot, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{ArithOp, HirExpr, HirLValue, HirType, IncDecOp};
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};

/// Resolve a `HirLValue` to its backing LLVM pointer.
///
/// `Local` / `Param` go through `LocalSlot::as_alloca` /
/// `ParamSlot::as_alloca`, which fail loudly if the slot is
/// `Direct` — sema's `param_analysis` and `for_of_range` should
/// route mutable / address-taken bindings through `Alloca` so a
/// write site here is unreachable on `Direct`.
pub(super) fn lvalue_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    lv: &HirLValue,
) -> Result<PointerValue<'ctx>, CodegenError> {
    match lv {
        HirLValue::Local(id) => cg
            .state
            .locals
            .get(&id.0)
            .ok_or_else(|| internal_err(msg::local_not_bound("lvalue", id.0)))?
            .as_alloca(),
        HirLValue::Param(id) => cg
            .state
            .params
            .get(&id.0)
            .ok_or_else(|| internal_err(msg::param_not_bound("lvalue", id.0)))?
            .as_alloca(),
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
        HirLValue::Error => Err(internal_err(
            "HirLValue::Error reached codegen — sema should have stopped compilation",
        )),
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
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    index: u32,
    origin: u32,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let st = cg
        .type_mapper
        .user_type(origin)
        .ok_or_else(|| internal_err(msg::struct_layout_missing(axle_hir::TypeId::new(origin))))?;
    let recv_val = cg.lower_expr(receiver)?;
    let recv_ptr = cg.as_ptr_or_spill(recv_val, labels::LL_LV_RECV_TMP)?;
    cg.builder
        .build_struct_gep(st, recv_ptr, index, &labels::ll_field_lvalue_gep(index))
        .map_err(Into::into)
}

/// GEP for `receiver[idx] = …`. Delegates to
/// [`super::mem::compute_index_gep`] so read and write paths stay
/// in lockstep.
fn index_lvalue_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    idx: &HirExpr,
) -> Result<PointerValue<'ctx>, CodegenError> {
    super::mem::compute_index_gep(cg, receiver, idx, labels::LL_LV_ARR_TMP, labels::LL_LV_IDX)
}

pub(super) fn assign<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    value: &HirExpr,
    target_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = lvalue_ptr(cg, target)?;
    let v = cg.lower_expr(value)?;
    // Coerce to the slot width before store — sema accepts narrower
    // initialisers for wider slots (e.g. `let n : i64 = i32_param`),
    // but LLVM `store` needs an exact-width match.
    let v = coerce_numeric(cg, v, target_ty)?;
    // Widen `Bool` to its array storage shape (i8) when writing to an
    // array element so LLVM sees consecutive byte-wide stores and can
    // vectorise / memset / memcpy them.
    let stored = if is_array_element_target(target) {
        super::array_storage::widen_to_storage(cg, v, target_ty)?
    } else {
        v
    };
    cg.builder.build_store(ptr, stored)?;
    refresh_local_cache_after_store(cg, target, v);
    Ok(v)
}

/// Refresh the per-block load cache after writing to `target`.
///
/// For `HirLValue::Local`, the value we just stored is exactly what
/// a subsequent read of the same local in the same block must
/// observe — record it directly so the next `load_local(id)` is a
/// cache hit instead of an `alloca` reload. This is store-forwarding
/// at the codegen level: at -O1+ mem2reg + GVN produce the same
/// shape, but at -O0 the unoptimised IR pays a load+store+load on
/// every `x = x + 1` style update. Dropping the second load matters
/// most in tight inner loops (rolling hash, accumulators, induction
/// counters that don't fit the for-of phi shape).
///
/// The heap-pointer cache for the same slot is **invalidated** in
/// the same call: `arr = otherArr` rebinds the buffer pointer, so
/// any cached `arr[i]` base pointer is stale. Caching the new
/// pointer would also be sound — the stored value *is* the new
/// buffer for pointer-typed locals — but it would mean threading
/// the pointer-typed `BasicValueEnum` through a narrow channel for
/// little gain in practice. Pessimistic invalidation keeps the
/// rule simple.
///
/// Field / index / deref writes go through pointers the cache
/// doesn't index, so they're a no-op here. Aliasing concerns
/// (call clobbers, `&local`) keep the same conservative full-clear
/// rules they had before — only the *single-local* invalidation is
/// upgraded to a store-forward.
fn refresh_local_cache_after_store<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    new_value: BasicValueEnum<'ctx>,
) {
    match target {
        HirLValue::Local(id) => {
            // Local stores never go through the array-element widening
            // (`is_array_element_target` returns false for `Local`), so
            // `new_value` matches the alloca's HIR-typed shape and is
            // safe to feed back into `load_local`.
            cg.record_local_load(id.0, new_value);
            cg.invalidate_heap_ptr(HeapPtrSlot::Local(id.0));
        }
        HirLValue::Param(id) => {
            // `load_param` doesn't currently consult the load cache,
            // but a heap-pointer-typed param assigned through a
            // mutable param slot still must drop the cached buffer
            // pointer.
            cg.invalidate_heap_ptr(HeapPtrSlot::Param(id.0));
        }
        _ => {}
    }
}

/// `true` when the lvalue points at an array slot — the only case
/// where storage may be wider than the HIR element type. Other lvalue
/// shapes (locals, fields, derefs) follow the natural HIR mapping
/// because the alloca / GEP was emitted with that exact type.
fn is_array_element_target(lv: &HirLValue) -> bool {
    matches!(lv, HirLValue::Index { .. })
}

pub(super) fn compound<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    target: &HirLValue,
    value: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = lvalue_ptr(cg, target)?;
    let llvm_ty = cg.type_mapper.map(result_ty)?;
    let current = cg.builder.build_load(llvm_ty, ptr, labels::LL_CPD_LOAD)?;
    let rhs = cg.lower_expr(value)?;
    let combined = apply_arith_op(cg, op, current, rhs, result_ty, labels::LL_CPD)?;
    cg.builder.build_store(ptr, combined)?;
    refresh_local_cache_after_store(cg, target, combined);
    Ok(combined)
}

pub(super) fn inc_dec<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    op: IncDecOp,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = lvalue_ptr(cg, target)?;
    let llvm_ty = cg.type_mapper.map(result_ty)?;
    let current = cg.builder.build_load(llvm_ty, ptr, labels::LL_ID_LOAD)?;
    let one: BasicValueEnum<'ctx> = match llvm_ty {
        inkwell::types::BasicTypeEnum::IntType(it) => it.const_int(1, true).into(),
        inkwell::types::BasicTypeEnum::FloatType(ft) => ft.const_float(1.0).into(),
        _ => return Err(internal_err("inc/dec on non-numeric lvalue")),
    };
    let arith_op = match op {
        IncDecOp::PreInc | IncDecOp::PostInc => ArithOp::Add,
        IncDecOp::PreDec | IncDecOp::PostDec => ArithOp::Sub,
    };
    let new_val = apply_arith_op(cg, arith_op, current, one, result_ty, labels::LL_ID)?;
    cg.builder.build_store(ptr, new_val)?;
    refresh_local_cache_after_store(cg, target, new_val);
    // Post-fix returns the old value, pre-fix the new one.
    Ok(match op {
        IncDecOp::PostInc | IncDecOp::PostDec => current,
        IncDecOp::PreInc | IncDecOp::PreDec => new_val,
    })
}

/// Apply an `ArithOp` to two same-typed scalar values, dispatching
/// on `result_ty` to pick float vs signed-int LLVM ops. Shared by
/// `compound` and `inc_dec` so the float/int dispatch table only
/// lives in one place — adding a new ArithOp variant fails to
/// compile in both call sites at once.
///
/// Both operands are coerced to `result_ty` before dispatch so a
/// compound like `n_i64 += i32_literal` doesn't feed mismatched
/// widths to `build_int_signed_div` (which is invalid LLVM IR).
fn apply_arith_op<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    lhs: BasicValueEnum<'ctx>,
    rhs: BasicValueEnum<'ctx>,
    result_ty: &HirType,
    label: &str,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let lhs = coerce_numeric(cg, lhs, result_ty)?;
    let rhs = coerce_numeric(cg, rhs, result_ty)?;
    if matches!(result_ty, HirType::F32 | HirType::F64) {
        let b = &cg.builder;
        let l = lhs.into_float_value();
        let r = rhs.into_float_value();
        let out = match op {
            ArithOp::Add => b.build_float_add(l, r, label)?,
            ArithOp::Sub => b.build_float_sub(l, r, label)?,
            ArithOp::Mul => b.build_float_mul(l, r, label)?,
            ArithOp::Div => b.build_float_div(l, r, label)?,
            ArithOp::Mod => b.build_float_rem(l, r, label)?,
        };
        Ok(out.into())
    } else {
        let b = &cg.builder;
        let l = lhs.into_int_value();
        let r = rhs.into_int_value();
        let out: IntValue<'ctx> = match op {
            ArithOp::Add => b.build_int_add(l, r, label)?,
            ArithOp::Sub => b.build_int_sub(l, r, label)?,
            ArithOp::Mul => b.build_int_mul(l, r, label)?,
            ArithOp::Div => b.build_int_signed_div(l, r, label)?,
            ArithOp::Mod => b.build_int_signed_rem(l, r, label)?,
        };
        Ok(out.into())
    }
}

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
