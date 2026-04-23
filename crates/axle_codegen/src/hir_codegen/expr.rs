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
use crate::labels;
use axle_hir::{HirExpr, HirExprKind, HirType};
use inkwell::values::BasicValueEnum;

/// Lower a `HirExpr` into an LLVM value.
pub(super) fn lower<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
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
        // Audit C2: top-level `let`/`const` have a dedicated variant
        // so they can never collide with the old `Local(u32::MAX)`
        // sentinel. Module-level LLVM global emission is still a
        // follow-up (real samples don't exercise it yet), so surface
        // as `Unsupported` rather than silently falling through.
        HirExprKind::Global(id) => {
            let name = cg
                .hir
                .globals
                .get(id.0 as usize)
                .map(|g| g.name.clone())
                .unwrap_or_else(|| format!("<GlobalId({})>", id.0));
            Err(CodegenError::Unsupported {
                feature: format!(
                    "top-level globals are not yet emitted as LLVM module globals \
                     (referenced: `{}`)",
                    name
                ),
            })
        }

        HirExprKind::ArithBinary(b) => super::ops::arith(cg, b.op, &b.lhs, &b.rhs, &expr.ty),
        HirExprKind::CmpBinary(b) => super::ops::cmp(cg, b.op, &b.lhs, &b.rhs),
        HirExprKind::BitBinary(b) => super::ops::bit(cg, b.op, &b.lhs, &b.rhs),
        HirExprKind::Unary(u) => super::ops::unary(cg, u.op, &u.operand, &expr.ty),
        HirExprKind::LogicBinary(b) => super::logic::logic(cg, b.op, &b.lhs, &b.rhs),

        HirExprKind::Call(c) => super::calls::lower_call(cg, &c.target, &c.args, &expr.ty),

        HirExprKind::Assign(a) => super::assignment::assign(cg, &a.target, &a.value),
        HirExprKind::Compound(c) => {
            super::assignment::compound(cg, c.op, &c.target, &c.value, &expr.ty)
        }
        HirExprKind::IncDec(d) => {
            super::assignment::inc_dec(cg, &d.target, d.op, &expr.ty)
        }
        HirExprKind::AddrOf(inner) => super::assignment::addr_of(cg, inner),
        HirExprKind::Deref(inner) => super::assignment::deref(cg, inner, &expr.ty),

        HirExprKind::Ternary(c) => {
            super::control::ternary(cg, &c.cond, &c.then_expr, &c.else_expr, &expr.ty)
        }
        HirExprKind::If(c) => {
            super::control::if_expr(cg, &c.cond, &c.then_expr, &c.else_expr, &expr.ty)
        }
        HirExprKind::Block(b) => super::control::block_expr(cg, b),

        HirExprKind::Cast(c) => super::casts::lower(cg, &c.expr, &c.to, c.kind),
        HirExprKind::TupleInit(elems) => super::aggregates::tuple_init(cg, elems, &expr.ty),
        HirExprKind::ArrayInit(elems) => super::aggregates::array_init(cg, elems, &expr.ty),
        HirExprKind::This => super::aggregates::this_expr(cg, &expr.ty),
        HirExprKind::ScopedPath { .. } => super::aggregates::scoped_path(cg),

        HirExprKind::Field(f) => {
            super::mem::field(cg, &f.receiver, f.index, f.origin, &expr.ty)
        }
        // Audit C3 / BUG-SEMA-11: `?.` now has a dedicated HIR variant
        // so codegen can emit a real null guard. Until the guard
        // lowering lands (it needs a `phi` between null and the field
        // load), surface the feature as Unsupported instead of
        // silently dereferencing the receiver like the old shared
        // `Field` path did.
        HirExprKind::SafeField(_) => Err(CodegenError::Unsupported {
            feature:
                "`?.` safe field access — sema now produces a dedicated HIR variant but \
                 codegen null-guard lowering is a follow-up"
                    .into(),
        }),
        HirExprKind::Index(i) => {
            super::mem::index(cg, &i.receiver, &i.idx, &expr.ty)
        }
        HirExprKind::StructInit(s) => super::mem::struct_init(cg, s.ty, &s.fields),
        HirExprKind::HeapAlloc(a) => super::allocation::heap_alloc(cg, a.ty, &a.args),
        HirExprKind::StackAlloc(a) => super::allocation::stack_alloc(cg, a.ty, &a.args),
        HirExprKind::ArenaAlloc(a) => super::allocation::arena_alloc(cg, a.ty, &a.args),
        HirExprKind::SharedAlloc(a) => super::allocation::shared_alloc(cg, a.ty, &a.args),
        HirExprKind::MallocArray(m) => super::mem::malloc_array(cg, &m.elem, &m.count),

        HirExprKind::RefcountInc(inner) => super::misc::refcount_inc(cg, inner),
        HirExprKind::RefcountDec(inner) => super::misc::refcount_dec(cg, inner),

        HirExprKind::RangeBinary(r) => super::pending::range_binary(cg, &r.lo, &r.hi),
        HirExprKind::StringConcat { parts } => super::strings::string_concat(cg, parts),

        HirExprKind::Spawn(inner) => super::concurrency::spawn_expr(cg, inner),
        HirExprKind::AsyncBlock(b) => super::pending::async_block(cg, b),
        HirExprKind::Await(a) => super::concurrency::await_expr(
            cg,
            &a.future,
            a.timeout.as_deref(),
            &expr.ty,
        ),

        HirExprKind::TypeCheck(_) => super::pending::type_check(cg),

        HirExprKind::Match(m) => {
            super::match_expr::match_expr(cg, &m.scrutinee, &m.arms, &expr.ty)
        }

        HirExprKind::Lambda(_) => super::pending::lambda(cg),

        HirExprKind::Error => Err(CodegenError::Internal {
            message: "hir_codegen: HirExpr::Error reached codegen".into(),
        }),
    }
}

fn lower_int_literal<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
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

fn lower_float_literal<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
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

fn lower_string_literal<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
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
    let name = labels::ll_string_global(id);
    let global = cg.builder.build_global_string_ptr(
        bytes.to_str().unwrap_or(""),
        &name,
    )?;
    cg.string_globals.insert(id, global);
    Ok(global.as_pointer_value().into())
}

fn load_local<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    id: u32,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = cg.locals.get(&id).copied().ok_or_else(|| {
        CodegenError::Internal {
            message: format!("hir_codegen: LocalId({}) not bound", id),
        }
    })?;
    let llvm_ty = cg.type_mapper.map(ty)?;
    Ok(cg.builder.build_load(llvm_ty, ptr, &labels::ll_load_local(id))?)
}

fn load_param<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    id: u32,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = cg.params.get(&id).copied().ok_or_else(|| {
        CodegenError::Internal {
            message: format!("hir_codegen: ParamId({}) not bound", id),
        }
    })?;
    let llvm_ty = cg.type_mapper.map(ty)?;
    Ok(cg.builder.build_load(llvm_ty, ptr, &labels::ll_load_param(id))?)
}
