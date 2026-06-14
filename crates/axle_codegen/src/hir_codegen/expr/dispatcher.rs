//! HIR expression dispatcher — pure `match HirExprKind` router.
//!
//! Every variant routes to a focused lowerer in a sibling
//! module (`ops`, `mem`, `aggregates`, `casts`, …) or, for
//! leaves, to `expr::leaves`. The dispatcher itself emits no
//! IR.

use super::leaves;
use super::ProgramCodegen;
use super::{
    aggregates, allocation, assignment, calls, casts, concurrency, control, logic, match_expr, mem,
    ops, range_value, refcount, rtti, strings, stubs,
};
use crate::error::{internal_err, msg, CodegenError};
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
        HirExprKind::BoolLiteral(b) => leaves::literals::lower_bool(cg, *b),
        HirExprKind::CharLiteral(c) => leaves::literals::lower_char(cg, *c),
        HirExprKind::StringLiteral(id) => leaves::string_literal::lower(cg, id.0),
        HirExprKind::NullLiteral => leaves::literals::lower_null(cg),

        HirExprKind::Local(id) => leaves::locals::load_local(cg, id.0, &expr.ty),
        HirExprKind::Param(id) => leaves::locals::load_param(cg, id.0, &expr.ty),
        // Top-level `let`/`const` globals are compile-time constants;
        // sema stamped the value on the `HirGlobal`, so the read
        // materialises that constant inline (no module storage).
        HirExprKind::Global(id) => leaves::globals::load_global(cg, id.0),

        HirExprKind::ArithBinary(b) => ops::arith(cg, b.op, &b.lhs, &b.rhs, &expr.ty),
        HirExprKind::CmpBinary(b) => ops::cmp(cg, b.op, &b.lhs, &b.rhs, &b.unified_ty),
        HirExprKind::BitBinary(b) => ops::bit(cg, b.op, &b.lhs, &b.rhs),
        HirExprKind::Unary(u) => ops::unary(cg, u.op, &u.operand, &expr.ty),
        HirExprKind::LogicBinary(b) => logic::logic(cg, b.op, &b.lhs, &b.rhs),

        HirExprKind::Call(c) => {
            calls::lower_call(cg, &c.target, &c.args, &expr.ty, c.effect, expr.id)
        }

        HirExprKind::Assign(a) => assignment::assign(cg, &a.target, &a.value, &expr.ty),
        HirExprKind::Compound(c) => assignment::compound(cg, c.op, &c.target, &c.value, &expr.ty),
        HirExprKind::IncDec(d) => assignment::inc_dec(cg, &d.target, d.op, &expr.ty),
        HirExprKind::AddrOf(inner) => assignment::addr_of(cg, inner),
        HirExprKind::Deref(inner) => assignment::deref(cg, inner, &expr.ty),

        HirExprKind::Ternary(c) => {
            control::lower_diamond(cg, &c.cond, &c.then_expr, &c.else_expr, &expr.ty)
        }
        HirExprKind::If(c) => {
            control::lower_diamond(cg, &c.cond, &c.then_expr, &c.else_expr, &expr.ty)
        }
        HirExprKind::Block(b) => control::block_expr(cg, b),

        HirExprKind::Cast(c) => casts::lower(cg, &c.expr, &c.to, c.kind),
        HirExprKind::TupleInit(elems) => aggregates::tuple_init(cg, elems, &expr.ty),
        HirExprKind::TupleAccess { base, index } => aggregates::tuple_access(cg, base, *index),
        HirExprKind::ArrayInit(elems) => aggregates::array_init(cg, elems, &expr.ty),
        HirExprKind::ArrayRepeat {
            value,
            count,
            uninit_ok,
            strategy,
        } => aggregates::array_repeat(cg, value, count, *uninit_ok, *strategy),
        HirExprKind::This => aggregates::this_expr(cg, &expr.ty),
        HirExprKind::ScopedPath { namespace, name } => {
            aggregates::scoped_path(cg, *namespace, name)
        }
        HirExprKind::EnumCtor {
            enum_ty,
            discriminant,
            payload,
            ..
        } => aggregates::enum_ctor(cg, *enum_ty, *discriminant, payload),

        HirExprKind::Field(f) => {
            mem::field(cg, &f.receiver, f.index, f.origin, &expr.ty, f.load_attrs)
        }
        // `?.` emits a real null-guard diamond — null → null, else
        // GEP + load. See `mem::safe_field`.
        HirExprKind::SafeField(f) => {
            mem::safe_field(cg, &f.receiver, f.index, f.origin, &expr.ty, f.load_attrs)
        }
        HirExprKind::Index(i) => {
            mem::index(cg, &i.receiver, &i.idx, i.idx_signedness, i.check, &expr.ty)
        }
        HirExprKind::StructInit(s) => mem::struct_init(cg, s.ty, &s.fields),
        HirExprKind::HeapAlloc(a) => allocation::heap_alloc(cg, a.ty, &a.args, expr.id),
        HirExprKind::StackAlloc(a) => allocation::stack_alloc(cg, a.ty, &a.args, expr.id),
        HirExprKind::ArenaAlloc(a) => allocation::arena_alloc(cg, a.ty, &a.args, expr.id),
        HirExprKind::SharedAlloc(a) => allocation::shared_alloc(cg, a.ty, &a.args, expr.id),
        HirExprKind::MallocArray(m) => {
            mem::malloc_array(cg, &m.elem, &m.count, m.strategy, m.runtime_check)
        }

        HirExprKind::RefcountInc { class_id, inner } => {
            refcount::refcount_inc(cg, *class_id, inner)
        }
        HirExprKind::RefcountDec { class_id, inner } => {
            refcount::refcount_dec(cg, *class_id, inner)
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
            range_value::range_binary(cg, &r.lo, &r.hi, r.inclusive, elem_ty)
        }
        HirExprKind::StringConcat { parts } => strings::string_concat(cg, parts),

        HirExprKind::Spawn(inner) => concurrency::spawn_expr(cg, inner),
        HirExprKind::AsyncBlock(b) => stubs::async_block(cg, b),
        HirExprKind::Await(a) => concurrency::await_expr(cg, &a.future, a.runtime, &expr.ty),
        HirExprKind::TaskIsAlive(task) => concurrency::task_is_alive(cg, task),
        HirExprKind::FutureIsDone(fut) => concurrency::future_is_done(cg, fut),
        HirExprKind::AwaitTimeout(at) => {
            concurrency::await_timeout(cg, &at.future, &at.millis, &expr.ty)
        }
        HirExprKind::CoroCreate(cc) => concurrency::coro_create(cg, cc),

        HirExprKind::TypeCheck(t) => rtti::type_check(cg, &t.expr, t.against, t.negated),

        HirExprKind::Match(m) => match_expr::match_expr(cg, &m.scrutinee, &m.arms, &expr.ty),

        HirExprKind::Lambda(_) => stubs::lambda(cg),

        HirExprKind::NullCoalesce(nc) => control::null_coalesce(cg, &nc.lhs, &nc.rhs, &expr.ty),

        HirExprKind::Error => Err(internal_err(msg::HIR_ERROR_REACHED_CODEGEN)),
    }
}
