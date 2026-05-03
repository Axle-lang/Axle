//! HIR expression lowering.
//!
//! C.HIR.1 scope — leaf expressions only:
//! `IntLiteral`, `FloatLiteral`, `BoolLiteral`, `CharLiteral`,
//! `StringLiteral`, `NullLiteral`, `Local`, `Param`.
//!
//! Every other `HirExprKind` variant returns a TODO error so the
//! builder never silently produces bad IR.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, HirExprKind, HirType};
use inkwell::values::BasicValueEnum;

/// Lower a `HirExpr` into an LLVM value.
pub(super) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    expr: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match &expr.kind {
        HirExprKind::IntLiteral(v) => lower_int_literal(cg, *v, &expr.ty),
        HirExprKind::FloatLiteral(v) => lower_float_literal(cg, *v, &expr.ty),
        HirExprKind::BoolLiteral(b) => {
            Ok(cg.context.bool_type().const_int(*b as u64, false).into())
        }
        HirExprKind::CharLiteral(c) => Ok(cg.context.i32_type().const_int(*c as u64, false).into()),
        HirExprKind::StringLiteral(id) => lower_string_literal(cg, id.0),
        HirExprKind::NullLiteral => Ok(cg.opaque_ptr_type().const_null().into()),

        HirExprKind::Local(id) => load_local(cg, id.0, &expr.ty),
        HirExprKind::Param(id) => load_param(cg, id.0, &expr.ty),
        // Top-level `let`/`const` get their own HIR variant;
        // module-level LLVM global emission is still a follow-up, so
        // surface as `Unsupported` rather than silently falling through.
        HirExprKind::Global(id) => {
            let name = cg
                .hir
                .globals
                .get(id.0 as usize)
                .map(|g| g.name.clone())
                .unwrap_or_else(|| format!("<GlobalId({})>", id.0));
            Err(unsupported(format!(
                "top-level globals are not yet emitted as LLVM module globals \
                 (referenced: `{}`)",
                name
            )))
        }

        HirExprKind::ArithBinary(b) => super::ops::arith(cg, b.op, &b.lhs, &b.rhs, &expr.ty),
        HirExprKind::CmpBinary(b) => super::ops::cmp(cg, b.op, &b.lhs, &b.rhs),
        HirExprKind::BitBinary(b) => super::ops::bit(cg, b.op, &b.lhs, &b.rhs),
        HirExprKind::Unary(u) => super::ops::unary(cg, u.op, &u.operand, &expr.ty),
        HirExprKind::LogicBinary(b) => super::logic::logic(cg, b.op, &b.lhs, &b.rhs),

        HirExprKind::Call(c) => super::calls::lower_call(cg, &c.target, &c.args, &expr.ty),

        HirExprKind::Assign(a) => super::assignment::assign(cg, &a.target, &a.value, &expr.ty),
        HirExprKind::Compound(c) => {
            super::assignment::compound(cg, c.op, &c.target, &c.value, &expr.ty)
        }
        HirExprKind::IncDec(d) => super::assignment::inc_dec(cg, &d.target, d.op, &expr.ty),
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
        HirExprKind::ArrayRepeat { value, count } => {
            super::aggregates::array_repeat(cg, value, count)
        }
        HirExprKind::This => super::aggregates::this_expr(cg, &expr.ty),
        HirExprKind::ScopedPath { namespace, name } => {
            super::aggregates::scoped_path(cg, *namespace, name)
        }

        HirExprKind::Field(f) => super::mem::field(cg, &f.receiver, f.index, f.origin, &expr.ty),
        // `?.` emits a real null-guard diamond — null → null, else
        // GEP + load. See `mem::safe_field`.
        HirExprKind::SafeField(f) => {
            super::mem::safe_field(cg, &f.receiver, f.index, f.origin, &expr.ty)
        }
        HirExprKind::Index(i) => super::mem::index(cg, &i.receiver, &i.idx, &expr.ty),
        HirExprKind::StructInit(s) => super::mem::struct_init(cg, s.ty, &s.fields),
        HirExprKind::HeapAlloc(a) => super::allocation::heap_alloc(cg, a.ty, &a.args),
        HirExprKind::StackAlloc(a) => super::allocation::stack_alloc(cg, a.ty, &a.args),
        HirExprKind::ArenaAlloc(a) => super::allocation::arena_alloc(cg, a.ty, &a.args),
        HirExprKind::SharedAlloc(a) => super::allocation::shared_alloc(cg, a.ty, &a.args),
        HirExprKind::MallocArray(m) => super::mem::malloc_array(cg, &m.elem, &m.count),

        HirExprKind::RefcountInc(inner) => super::refcount::refcount_inc(cg, inner),
        HirExprKind::RefcountDec(inner) => super::refcount::refcount_dec(cg, inner),

        HirExprKind::RangeBinary(r) => {
            // Lower as a `{ T, T, i1 }` struct value. The element
            // type comes from `expr.ty`'s `Range(elem)` payload set
            // by sema.
            let elem_ty = match &expr.ty {
                HirType::Range(e) => e.as_ref(),
                _ => {
                    return Err(internal_err(
                        "RangeBinary expression typed as non-Range — sema/codegen invariant broken",
                    ));
                }
            };
            super::stubs::range_binary(cg, &r.lo, &r.hi, r.inclusive, elem_ty)
        }
        HirExprKind::StringConcat { parts } => super::strings::string_concat(cg, parts),

        HirExprKind::Spawn(inner) => super::concurrency::spawn_expr(cg, inner),
        HirExprKind::AsyncBlock(b) => super::stubs::async_block(cg, b),
        HirExprKind::Await(a) => {
            super::concurrency::await_expr(cg, &a.future, a.timeout.as_deref(), &expr.ty)
        }

        HirExprKind::TypeCheck(_) => super::stubs::type_check(cg),

        HirExprKind::Match(m) => super::match_expr::match_expr(cg, &m.scrutinee, &m.arms, &expr.ty),

        HirExprKind::Lambda(_) => super::stubs::lambda(cg),

        HirExprKind::NullCoalesce(nc) => {
            super::control::null_coalesce(cg, &nc.lhs, &nc.rhs, &expr.ty)
        }

        HirExprKind::Error => Err(internal_err(msg::HIR_ERROR_REACHED_CODEGEN)),
    }
}

fn lower_int_literal<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: i64,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let int_ty = match ty {
        HirType::I8 => cg.context.i8_type(),
        HirType::I16 => cg.context.i16_type(),
        HirType::I32 => cg.context.i32_type(),
        HirType::I64 => cg.context.i64_type(),
        other => return Err(internal_err(msg::int_literal_non_integer_type(other))),
    };
    Ok(int_ty.const_int(value as u64, true).into())
}

fn lower_float_literal<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: f64,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let float_ty = match ty {
        HirType::F32 => cg.context.f32_type(),
        HirType::F64 => cg.context.f64_type(),
        other => return Err(internal_err(msg::float_literal_non_float_type(other))),
    };
    Ok(float_ty.const_float(value).into())
}

fn lower_string_literal<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: u32,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if let Some(g) = cg.mcg.string_globals.get(&id) {
        return Ok(g.as_pointer_value().into());
    }
    let s = cg
        .hir
        .strings
        .get(id as usize)
        .ok_or_else(|| internal_err(msg::string_id_out_of_range(id)))?
        .clone();
    // Content-level dedup: two distinct HIR string IDs holding the
    // same body share a single module-scope global. Sema does not
    // intern by content (each `let a = "hi"; let b = "hi";` allocates
    // its own `HirStringId`), so without this check we'd emit a
    // fresh `@.str.N` per occurrence. The text cache is shared with
    // `intern_cstring` on the print path, so user `println("%d\n")`
    // also collapses with the auto-generated `%d\n` format global.
    if let Some(cached) = cg.mcg.cstring_cache.get(s.as_str()).copied() {
        return Ok(cached.into());
    }
    let bytes = std::ffi::CString::new(s.as_bytes())
        .map_err(|e| internal_err(msg::interior_nul_in_string(e)))?;
    let name = labels::ll_string_global(id);
    let global = cg
        .mcg
        .builder
        .build_global_string_ptr(bytes.to_str().unwrap_or(""), &name)?;
    cg.mcg.string_globals.insert(id, global);
    cg.mcg.cstring_cache.insert(s, global.as_pointer_value());
    Ok(global.as_pointer_value().into())
}

fn load_local<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: u32,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Look up the slot first so the `Direct` short-circuit doesn't
    // spend a hash lookup against the per-block load cache for a
    // binding that was never alloca'd. The cache only caches
    // alloca-backed loads — Direct slots return their SSA value
    // verbatim with no IR emitted.
    let slot = *cg
        .state
        .locals
        .get(&id)
        .ok_or_else(|| internal_err(msg::local_not_bound("load", id)))?;
    match slot {
        super::slot::LocalSlot::Direct(v) => Ok(v),
        super::slot::LocalSlot::Alloca(ptr) => {
            if let Some(cached) = cg.cached_local_load(id) {
                return Ok(cached);
            }
            let llvm_ty = cg.mcg.type_mapper.map(ty)?;
            let value = cg
                .mcg
                .builder
                .build_load(llvm_ty, ptr, &labels::ll_load_local(id))?;
            cg.record_local_load(id, value);
            Ok(value)
        }
    }
}

fn load_param<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    id: u32,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let slot = cg
        .state
        .params
        .get(&id)
        .ok_or_else(|| internal_err(msg::param_not_bound("load", id)))?;
    let llvm_ty = cg.mcg.type_mapper.map(ty)?;
    slot.read(&cg.mcg.builder, llvm_ty, &labels::ll_load_param(id))
}
