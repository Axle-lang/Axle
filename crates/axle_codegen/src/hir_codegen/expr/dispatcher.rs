//! HIR expression dispatcher — pure `match HirExprKind` router.
//!
//! Every variant routes to a focused lowerer in a sibling
//! module (`ops`, `mem`, `aggregates`, `casts`, …) or, for
//! leaves, to `expr::leaves`. The dispatcher itself emits no
//! IR.

use super::leaves;
use super::ProgramCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::hir_codegen::alloc::transitions;
use axle_hir::{HirExpr, HirExprKind, HirType};
use inkwell::values::BasicValueEnum;

/// Lower a `HirExpr` into an LLVM value.
pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    expr: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match &expr.kind {
        HirExprKind::IntLiteral(v) => leaves::literals::lower_int(cg, *v, &expr.ty),
        HirExprKind::FloatLiteral(v) => leaves::literals::lower_float(cg, *v, &expr.ty),
        HirExprKind::BoolLiteral(b) => {
            Ok(cg.context.bool_type().const_int(*b as u64, false).into())
        }
        HirExprKind::CharLiteral(c) => Ok(cg.context.i32_type().const_int(*c as u64, false).into()),
        HirExprKind::StringLiteral(id) => leaves::string_literal::lower(cg, id.0),
        HirExprKind::NullLiteral => Ok(cg.opaque_ptr_type().const_null().into()),

        HirExprKind::Local(id) => leaves::locals::load_local(cg, id.0, &expr.ty),
        HirExprKind::Param(id) => leaves::locals::load_param(cg, id.0, &expr.ty),
        // Top-level `let`/`const` globals are well-formed at sema
        // (used by escape / ownership analyses) but module-level
        // LLVM global emission is still queued. Surface as
        // `Unsupported` with the referenced symbol name so the
        // user gets a pointed message. Sema's
        // `checks::unsupported_features` deliberately does NOT
        // reject this shape.
        HirExprKind::Global(id) => {
            let name = cg
                .hir
                .globals
                .get(id.0 as usize)
                .map(|g| g.name.clone())
                .unwrap_or_else(|| crate::labels::ll_unknown_global_label(id.0));
            Err(unsupported(msg::top_level_global_unsupported(&name)))
        }

        HirExprKind::ArithBinary(b) => super::ops::arith(cg, b.op, &b.lhs, &b.rhs, &expr.ty),
        HirExprKind::CmpBinary(b) => super::ops::cmp(cg, b.op, &b.lhs, &b.rhs, &b.unified_ty),
        HirExprKind::BitBinary(b) => super::ops::bit(cg, b.op, &b.lhs, &b.rhs),
        HirExprKind::Unary(u) => super::ops::unary(cg, u.op, &u.operand, &expr.ty),
        HirExprKind::LogicBinary(b) => super::logic::logic(cg, b.op, &b.lhs, &b.rhs),

        HirExprKind::Call(c) => super::calls::lower_call(cg, &c.target, &c.args, &expr.ty, expr.id),

        HirExprKind::Assign(a) => super::assignment::assign(cg, &a.target, &a.value, &expr.ty),
        HirExprKind::Compound(c) => {
            super::assignment::compound(cg, c.op, &c.target, &c.value, &expr.ty)
        }
        HirExprKind::IncDec(d) => super::assignment::inc_dec(cg, &d.target, d.op, &expr.ty),
        HirExprKind::AddrOf(inner) => super::assignment::addr_of(cg, inner),
        HirExprKind::Deref(inner) => super::assignment::deref(cg, inner, &expr.ty),

        HirExprKind::Ternary(c) => {
            super::control::lower_diamond(cg, &c.cond, &c.then_expr, &c.else_expr, &expr.ty)
        }
        HirExprKind::If(c) => {
            super::control::lower_diamond(cg, &c.cond, &c.then_expr, &c.else_expr, &expr.ty)
        }
        HirExprKind::Block(b) => super::control::block_expr(cg, b),

        HirExprKind::Cast(c) => super::casts::lower(cg, &c.expr, &c.to, c.kind),
        HirExprKind::TupleInit(elems) => super::aggregates::tuple_init(cg, elems, &expr.ty),
        HirExprKind::TupleAccess { base, index } => {
            super::aggregates::tuple_access(cg, base, *index)
        }
        HirExprKind::ArrayInit(elems) => super::aggregates::array_init(cg, elems, &expr.ty),
        HirExprKind::ArrayRepeat {
            value,
            count,
            uninit_ok,
            strategy,
        } => super::aggregates::array_repeat(cg, value, count, *uninit_ok, *strategy),
        HirExprKind::This => super::aggregates::this_expr(cg, &expr.ty),
        HirExprKind::ScopedPath { namespace, name } => {
            super::aggregates::scoped_path(cg, *namespace, name)
        }

        HirExprKind::Field(f) => {
            super::mem::field(cg, &f.receiver, f.index, f.origin, &expr.ty, f.load_attrs)
        }
        // `?.` emits a real null-guard diamond — null → null, else
        // GEP + load. See `mem::safe_field`.
        HirExprKind::SafeField(f) => {
            super::mem::safe_field(cg, &f.receiver, f.index, f.origin, &expr.ty, f.load_attrs)
        }
        HirExprKind::Index(i) => {
            super::mem::index(cg, &i.receiver, &i.idx, i.idx_signedness, i.check, &expr.ty)
        }
        HirExprKind::StructInit(s) => super::mem::struct_init(cg, s.ty, &s.fields),
        HirExprKind::HeapAlloc(a) => super::allocation::heap_alloc(cg, a.ty, &a.args),
        HirExprKind::StackAlloc(a) => super::allocation::stack_alloc(cg, a.ty, &a.args),
        HirExprKind::ArenaAlloc(a) => super::allocation::arena_alloc(cg, a.ty, &a.args),
        HirExprKind::SharedAlloc(a) => super::allocation::shared_alloc(cg, a.ty, &a.args),
        HirExprKind::MallocArray(m) => {
            super::mem::malloc_array(cg, &m.elem, &m.count, m.runtime_check)
        }

        HirExprKind::RefcountInc { class_id, inner } => {
            super::refcount::refcount_inc(cg, *class_id, inner)
        }
        HirExprKind::RefcountDec { class_id, inner } => {
            super::refcount::refcount_dec(cg, *class_id, inner)
        }
        HirExprKind::ShareOwned(inner) => transitions::emit_share_owned(cg, inner, &expr.ty),
        HirExprKind::TryUnwrapShared(inner) => transitions::emit_try_unwrap(cg, inner, &expr.ty),
        HirExprKind::Downgrade(inner) => transitions::emit_downgrade(cg, inner),
        HirExprKind::UpgradeWeak(inner) => transitions::emit_upgrade(cg, inner),
        HirExprKind::WeakDec(inner) => transitions::emit_weak_dec(cg, inner),

        HirExprKind::RangeBinary(r) => {
            // Lower as a `{ T, T, i1 }` struct value. The element
            // type comes from `expr.ty`'s `Range(elem)` payload set
            // by sema.
            let elem_ty = match &expr.ty {
                HirType::Range(e) => e.as_ref(),
                _ => {
                    return Err(internal_err(msg::RANGE_BINARY_NON_RANGE_TYPE));
                }
            };
            super::range_value::range_binary(cg, &r.lo, &r.hi, r.inclusive, elem_ty)
        }
        HirExprKind::StringConcat { parts } => super::strings::string_concat(cg, parts),

        HirExprKind::Spawn(inner) => super::concurrency::spawn_expr(cg, inner),
        HirExprKind::AsyncBlock(b) => super::stubs::async_block(cg, b),
        HirExprKind::Await(a) => {
            super::concurrency::await_expr(cg, &a.future, a.timeout.as_deref(), &expr.ty)
        }

        HirExprKind::TypeCheck(t) => super::rtti::type_check(cg, &t.expr, t.against, t.negated),

        HirExprKind::Match(m) => super::match_expr::match_expr(cg, &m.scrutinee, &m.arms, &expr.ty),

        HirExprKind::Lambda(_) => super::stubs::lambda(cg),

        HirExprKind::NullCoalesce(nc) => {
            super::control::null_coalesce(cg, &nc.lhs, &nc.rhs, &expr.ty)
        }

        HirExprKind::Error => Err(internal_err(msg::HIR_ERROR_REACHED_CODEGEN)),
    }
}
