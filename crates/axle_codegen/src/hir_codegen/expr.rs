//! HIR expression lowering.
//!
//! C.HIR.1 scope — leaf expressions only:
//! `IntLiteral`, `FloatLiteral`, `BoolLiteral`, `CharLiteral`,
//! `StringLiteral`, `NullLiteral`, `Local`, `Param`.
//!
//! Every other `HirExprKind` variant returns a TODO error so the
//! builder never silently produces bad IR.

use super::HirCodegen;
use crate::error::CodegenError;
use axle_hir::{HirExpr, HirExprKind, HirType};
use inkwell::values::BasicValueEnum;

/// Lower a `HirExpr` into an LLVM value.
pub(super) fn lower<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    expr: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match &expr.kind {
        HirExprKind::IntLiteral(v) => lower_int_literal(cg, *v, &expr.ty),
        HirExprKind::FloatLiteral(v) => lower_float_literal(cg, *v, &expr.ty),
        HirExprKind::BoolLiteral(b) => Ok(cg
            .context
            .bool_type()
            .const_int(*b as u64, false)
            .into()),
        HirExprKind::CharLiteral(c) => Ok(cg
            .context
            .i32_type()
            .const_int(*c as u64, false)
            .into()),
        HirExprKind::StringLiteral(id) => lower_string_literal(cg, id.0),
        HirExprKind::NullLiteral => Ok(cg
            .context
            .ptr_type(inkwell::AddressSpace::default())
            .const_null()
            .into()),

        HirExprKind::Local(id) => load_local(cg, id.0, &expr.ty),
        HirExprKind::Param(id) => load_param(cg, id.0, &expr.ty),

        HirExprKind::ArithBinary { op, lhs, rhs } => {
            super::ops::arith(cg, *op, lhs, rhs, &expr.ty)
        }
        HirExprKind::CmpBinary { op, lhs, rhs } => super::ops::cmp(cg, *op, lhs, rhs),
        HirExprKind::BitBinary { op, lhs, rhs } => super::ops::bit(cg, *op, lhs, rhs),
        HirExprKind::Unary { op, operand } => super::ops::unary(cg, *op, operand, &expr.ty),
        HirExprKind::LogicBinary { op, lhs, rhs } => super::logic::logic(cg, *op, lhs, rhs),

        HirExprKind::Call { target, args } => super::calls::lower_call(cg, target, args, &expr.ty),

        HirExprKind::Assign { target, value } => super::assignment::assign(cg, target, value),
        HirExprKind::Compound { op, target, value } => {
            super::assignment::compound(cg, *op, target, value, &expr.ty)
        }
        HirExprKind::IncDec { target, op } => {
            super::assignment::inc_dec(cg, target, *op, &expr.ty)
        }
        HirExprKind::AddrOf(inner) => super::assignment::addr_of(cg, inner),
        HirExprKind::Deref(inner) => super::assignment::deref(cg, inner, &expr.ty),

        HirExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => super::control::ternary(cg, cond, then_expr, else_expr, &expr.ty),
        HirExprKind::If {
            cond,
            then_expr,
            else_expr,
        } => super::control::if_expr(cg, cond, then_expr, else_expr, &expr.ty),
        HirExprKind::Block(b) => super::control::block_expr(cg, b),

        HirExprKind::Cast { expr: inner, to, kind } => {
            super::casts::lower(cg, inner, to, *kind)
        }
        HirExprKind::TupleInit(elems) => super::aggregates::tuple_init(cg, elems, &expr.ty),
        HirExprKind::ArrayInit(elems) => super::aggregates::array_init(cg, elems, &expr.ty),
        HirExprKind::This => super::aggregates::this_expr(cg, &expr.ty),
        HirExprKind::ScopedPath { .. } => super::aggregates::scoped_path(cg),

        HirExprKind::Field { receiver, index, origin } => {
            super::mem::field(cg, receiver, *index, *origin, &expr.ty)
        }
        HirExprKind::Index { receiver, idx } => {
            super::mem::index(cg, receiver, idx, &expr.ty)
        }
        HirExprKind::StructInit { ty, fields } => {
            super::mem::struct_init(cg, *ty, fields)
        }
        HirExprKind::HeapAlloc { ty, args } => super::mem::heap_alloc(cg, *ty, args),
        HirExprKind::StackAlloc { ty, args } => super::mem::stack_alloc(cg, *ty, args),
        HirExprKind::ArenaAlloc { ty, args, .. } => super::mem::arena_alloc(cg, *ty, args),
        HirExprKind::SharedAlloc { ty, args } => super::mem::shared_alloc(cg, *ty, args),
        HirExprKind::MallocArray { elem, count } => super::mem::malloc_array(cg, elem, count),

        HirExprKind::RefcountInc(inner) => super::misc::refcount_inc(cg, inner),
        HirExprKind::RefcountDec(inner) => super::misc::refcount_dec(cg, inner),

        HirExprKind::RangeBinary { lo, hi, .. } => super::misc::range_binary(cg, lo, hi),
        HirExprKind::StringConcat { parts } => super::misc::string_concat(cg, parts),

        HirExprKind::Spawn(inner) => super::misc::spawn(cg, inner),
        HirExprKind::AsyncBlock(b) => super::misc::async_block(cg, b),
        HirExprKind::Await { future, timeout } => {
            super::misc::await_expr(cg, future, timeout.as_deref(), &expr.ty)
        }

        HirExprKind::TypeCheck { .. } => super::misc::type_check(cg),

        HirExprKind::Match { scrutinee, arms } => {
            super::misc::match_expr(cg, scrutinee, arms, &expr.ty)
        }

        HirExprKind::Lambda(_) => super::misc::lambda(cg),

        HirExprKind::Error => Err(CodegenError::Internal {
            message: "hir_codegen: HirExpr::Error reached codegen".into(),
        }),
    }
}

fn lower_int_literal<'ctx>(
    cg: &HirCodegen<'ctx>,
    value: i64,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let int_ty = match ty {
        HirType::I8 => cg.context.i8_type(),
        HirType::I16 => cg.context.i16_type(),
        HirType::I32 => cg.context.i32_type(),
        HirType::I64 => cg.context.i64_type(),
        other => {
            return Err(CodegenError::Internal {
                message: format!("IntLiteral with non-integer HirType: {:?}", other),
            })
        }
    };
    Ok(int_ty.const_int(value as u64, true).into())
}

fn lower_float_literal<'ctx>(
    cg: &HirCodegen<'ctx>,
    value: f64,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let float_ty = match ty {
        HirType::F32 => cg.context.f32_type(),
        HirType::F64 => cg.context.f64_type(),
        other => {
            return Err(CodegenError::Internal {
                message: format!("FloatLiteral with non-float HirType: {:?}", other),
            })
        }
    };
    Ok(float_ty.const_float(value).into())
}

fn lower_string_literal<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    id: u32,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if let Some(g) = cg.string_globals.get(&id) {
        return Ok(g.as_pointer_value().into());
    }
    let s = cg
        .strings
        .get(id as usize)
        .ok_or_else(|| CodegenError::Internal {
            message: format!("string id {} out of range", id),
        })?
        .clone();
    let bytes = std::ffi::CString::new(s.as_bytes())
        .map_err(|e| CodegenError::Internal {
            message: format!("interior NUL in string literal: {}", e),
        })?;
    let name = format!(".str.{}", id);
    let global = cg.builder.build_global_string_ptr(
        bytes.to_str().unwrap_or(""),
        &name,
    ).map_err(|e| CodegenError::LlvmError { message: e.to_string() })?;
    cg.string_globals.insert(id, global);
    Ok(global.as_pointer_value().into())
}

fn load_local<'ctx>(
    cg: &HirCodegen<'ctx>,
    id: u32,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = cg.locals.get(&id).copied().ok_or_else(|| {
        CodegenError::Internal {
            message: format!("hir_codegen: LocalId({}) not bound", id),
        }
    })?;
    let llvm_ty = cg.type_mapper.map(ty)?;
    cg.builder
        .build_load(llvm_ty, ptr, &format!("load.local.{}", id))
        .map_err(|e| CodegenError::LlvmError {
            message: e.to_string(),
        })
}

fn load_param<'ctx>(
    cg: &HirCodegen<'ctx>,
    id: u32,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = cg.params.get(&id).copied().ok_or_else(|| {
        CodegenError::Internal {
            message: format!("hir_codegen: ParamId({}) not bound", id),
        }
    })?;
    let llvm_ty = cg.type_mapper.map(ty)?;
    cg.builder
        .build_load(llvm_ty, ptr, &format!("load.param.{}", id))
        .map_err(|e| CodegenError::LlvmError {
            message: e.to_string(),
        })
}
