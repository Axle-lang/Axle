//! HIR expression dispatcher — pure `match HirExprKind` router.
//!
//! Every variant routes to a focused lowerer in a sibling
//! module (`ops`, `mem`, `aggregates`, `casts`, …) or, for
//! leaves, to `expr::leaves`. The dispatcher itself emits no
//! IR.

use axle_hir::{HirExpr, HirExprKind};

use axle_codegen_kernel::ir::Value;

use super::{
    aggregates, allocation, assignment, calls, casts, concurrency, control, fn_value, layout_query,
    leaves, logic, match_expr, mem, ops, range_value, refcount, rtti, strings, stubs,
    ProgramCodegen,
};
use crate::attribution::{mark, note, recording};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::transitions;
use crate::hir_codegen::closures;

/// Lower a `HirExpr` into an LLVM value.
///
/// Observed when — and only when — an [`attribution`](crate::attribution)
/// recorder is live on this thread, so the node that produced each emitted SSA
/// value can be named afterwards. The observation reads the builder's position
/// and emits nothing: a module built with the recorder on is byte-identical to
/// one built without it, which is a test rather than a claim.
pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    expr: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    if !recording() {
        return lower_kind(cg, expr);
    }
    let before = mark(cg.ir().insert_block());
    let value = lower_kind(cg, expr)?;
    note(expr, before, cg.ir().insert_block());
    Ok(value)
}

/// The routing table itself — one arm per `HirExprKind`, no wildcard, emits no
/// IR of its own (CONV-002/003).
fn lower_kind<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    expr: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    match &expr.kind {
        HirExprKind::Prefetch(place) => mem::prefetch::lower(cg, place),
        HirExprKind::IntLiteral(v) => leaves::literals::lower_int(cg, *v, &expr.ty),
        HirExprKind::LayoutQuery(q) => layout_query::lower(cg, q),
        HirExprKind::FloatLiteral(v) => leaves::literals::lower_float(cg, *v, &expr.ty),
        HirExprKind::BoolLiteral(b) => leaves::literals::lower_bool(cg, *b),
        HirExprKind::CharLiteral(c) => leaves::literals::lower_char(cg, *c),
        HirExprKind::StringLiteral(id) => leaves::string_literal::lower(cg, id.0),
        HirExprKind::NullLiteral => leaves::literals::lower_null(cg),

        HirExprKind::Local(id) => leaves::locals::load_local(cg, id.0),
        HirExprKind::Param(id) => leaves::locals::load_param(cg, id.0),
        // Top-level `let`/`const` globals are compile-time constants;
        // sema stamped the value on the `HirGlobal`, so the read
        // materialises that constant inline (no module storage).
        HirExprKind::Global(id) => leaves::globals::load_global(cg, id.0),

        HirExprKind::ArithBinary(b) => ops::arith(cg, b, &expr.ty),
        HirExprKind::CmpBinary(b) => {
            ops::cmp(cg, b.op, &b.lhs, &b.rhs, &b.unified_ty, b.signedness)
        }
        HirExprKind::BitBinary(b) => ops::bit(cg, b, &expr.ty),
        HirExprKind::Unary(u) => ops::unary(cg, u.op, &u.operand, &expr.ty),
        HirExprKind::LogicBinary(b) => logic::logic(cg, b.op, &b.lhs, &b.rhs),

        HirExprKind::Call(c) => {
            calls::lower_call(cg, &c.target, &c.args, &expr.ty, &c.effect, expr.id)
        }

        HirExprKind::Assign(a) => assignment::assign(cg, &a.target, &a.value, &expr.ty),
        HirExprKind::Compound(c) => assignment::compound(cg, c.op, &c.target, &c.value, &expr.ty),
        HirExprKind::IncDec(d) => assignment::inc_dec(cg, &d.target, d.op, &expr.ty),
        HirExprKind::AddrOf(inner) => assignment::addr_of(cg, inner),
        HirExprKind::Deref(inner) => assignment::deref(cg, inner, &expr.ty),

        HirExprKind::Ternary(c) => {
            control::lower_diamond(cg, &c.cond, &c.then_expr, &c.else_expr, &expr.ty)
        }
        HirExprKind::Block(b) => control::block_expr(cg, b, &expr.ty),

        HirExprKind::Cast(c) => casts::lower(cg, c),
        HirExprKind::TupleInit(elems) => aggregates::tuple_init(cg, elems, &expr.ty),
        HirExprKind::TupleAccess { base, index } => aggregates::tuple_access(cg, base, *index),
        HirExprKind::ArrayInit(elems) => aggregates::array_init(cg, elems, &expr.ty),
        HirExprKind::HeapArrayInit { elements, strategy } => {
            aggregates::heap_array_init(cg, elements, *strategy, &expr.ty)
        }
        HirExprKind::ArrayConcat {
            segments,
            strategy,
            copy_inc,
            atomicity,
        } => aggregates::array_concat(cg, segments, *strategy, *copy_inc, *atomicity, &expr.ty),
        HirExprKind::ArrayRepeat {
            value,
            count,
            uninit_ok,
            strategy,
            fill_byte,
            headered,
        } => aggregates::array_repeat(
            cg,
            value,
            count,
            aggregates::ArrayRepeatPlan {
                strategy: *strategy,
                fill_byte: *fill_byte,
                content: aggregates::InitialContent::from_uninit_ok(*uninit_ok),
                layout: aggregates::BufferLayout::from_headered(*headered),
            },
        ),
        HirExprKind::SelfExpr => aggregates::self_expr(cg),
        HirExprKind::ScopedPath { namespace, name } => {
            aggregates::scoped_path(cg, *namespace, name)
        }
        HirExprKind::EnumCtor {
            enum_ty,
            variant_index,
            discriminant,
            payload,
        } => aggregates::enum_ctor(
            cg,
            *enum_ty,
            aggregates::VariantSelector {
                index: *variant_index,
                discriminant: *discriminant,
            },
            payload,
        ),

        HirExprKind::Field(f) => {
            mem::field(cg, &f.receiver, f.index, f.origin, &expr.ty, f.load_attrs)
        }
        // `?.` emits a real null-guard diamond — null → null, else
        // GEP + load. See `mem::safe_field`.
        HirExprKind::SafeField(f) => {
            mem::safe_field(cg, &f.receiver, f.index, f.origin, &expr.ty, f.load_attrs)
        }
        HirExprKind::Index(i) => mem::index(
            cg,
            mem::IndexAccess {
                receiver: &i.receiver,
                idx: &i.idx,
                idx_signedness: i.idx_signedness,
                check: i.check,
                len_source: i.len_source,
            },
            &expr.ty,
        ),
        HirExprKind::ArrayLen(l) => mem::array_len(cg, l),
        HirExprKind::StructInit(s) => mem::struct_init(cg, s.ty, &s.fields),
        HirExprKind::HeapAlloc(a) => {
            allocation::heap_alloc(cg, allocation::AllocSite::new(a, expr.id))
        }
        HirExprKind::StackAlloc(a) => {
            allocation::stack_alloc(cg, allocation::AllocSite::new(a, expr.id))
        }
        // `HirArenaAllocation` carries no splice disposition: `ctor_inline`
        // never rewrites an arena site, so its constructor is always invoked.
        HirExprKind::ArenaAlloc(a) => allocation::arena_alloc(
            cg,
            allocation::AllocSite::invoked(a.ty, &a.args, expr.id).with_finalizer(a.finalizer),
        ),
        HirExprKind::SharedAlloc(a) => {
            allocation::shared_alloc(cg, allocation::AllocSite::new(a, expr.id))
        }
        HirExprKind::MallocArray(m) => mem::malloc_array(
            cg,
            &m.elem,
            &m.count,
            m.strategy,
            m.runtime_check,
            m.zero_data,
            m.supersedes.as_ref().map(|r| &*r.old),
        ),

        HirExprKind::RefcountInc {
            atomicity,
            nullability,
            inner,
            ..
        } => refcount::refcount_inc(cg, *atomicity, *nullability, inner),
        HirExprKind::RefcountDec {
            class_id,
            atomicity,
            nullability,
            inner,
        } => refcount::refcount_dec(cg, *class_id, *atomicity, *nullability, inner),
        HirExprKind::ShareOwned(inner) => transitions::emit_share_owned(cg, inner, &expr.ty),
        HirExprKind::TryUnwrapShared(u) => transitions::emit_try_unwrap(cg, u, &expr.ty),
        HirExprKind::Downgrade(inner) => transitions::emit_downgrade(cg, inner),
        HirExprKind::UpgradeWeak(inner) => transitions::emit_upgrade(cg, inner),
        HirExprKind::WeakDec(inner) => transitions::emit_weak_dec(cg, inner),

        HirExprKind::RangeBinary(r) => {
            range_value::range_binary(cg, &r.lo, &r.hi, r.inclusive, &expr.ty)
        }
        HirExprKind::StringConcat { parts } => strings::string_concat(cg, parts),

        HirExprKind::Spawn(inner) => concurrency::spawn_expr(cg, inner, expr.id),
        HirExprKind::AsyncBlock(b) => stubs::async_block(cg, b),
        HirExprKind::Await(a) => {
            concurrency::await_expr(cg, &a.future, a.runtime, &expr.ty, expr.id)
        }
        HirExprKind::TaskIsAlive(task) => concurrency::task_is_alive(cg, task),
        HirExprKind::FutureIsDone(fut) => concurrency::future_is_done(cg, fut),
        HirExprKind::AwaitTimeout(at) => {
            concurrency::await_timeout(cg, &at.future, &at.millis, &expr.ty, expr.id)
        }
        HirExprKind::CoroCreate(cc) => concurrency::coro_create(cg, cc),
        HirExprKind::JoinCreate(jc) => concurrency::join_create(cg, jc),

        HirExprKind::TypeCheck(t) => rtti::type_check(cg, &t.expr, t.against),

        HirExprKind::Match(m) => match_expr::match_expr(cg, &m.scrutinee, &m.arms, &expr.ty),

        // `match type` is resolved entirely by sema; a residual one here
        // means resolution was skipped — an internal error, never user-facing.
        HirExprKind::MatchType(_) => Err(internal_err(msg::MATCH_TYPE_REACHED_CODEGEN)),

        // A non-capturing lambda is hoisted to a top-level function by sema
        // and rewritten to `FnValue`; a surviving `Lambda` is a
        // capturing/rejected one and must never reach codegen.
        HirExprKind::Lambda(_) => stubs::lambda(cg),
        // A first-class function value: the fat `{ code, null_env }`
        // struct (`fn_value` builds the env-leading code pointer, adding
        // an adapter for a bare named fn).
        HirExprKind::FnValue(fid) => fn_value::lower(cg, *fid, &expr.ty),
        // A capturing closure: build the environment (each capture read in
        // this frame) and assemble the fat `{ code, env }` value.
        HirExprKind::Closure(c) => closures::lower_closure(cg, c),
        // Inside a hoisted body: read the i-th capture out of the trailing
        // env parameter.
        HirExprKind::EnvCapture(i) => closures::lower_env_capture(cg, *i),

        HirExprKind::NullCoalesce(nc) => control::null_coalesce(cg, nc, &expr.ty),

        HirExprKind::Error => Err(internal_err(msg::HIR_ERROR_REACHED_CODEGEN)),
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind,
        HirType, LambdaId,
    };

    use axle_codegen_kernel::ir::Context;

    use crate::error::CodegenError;
    use crate::hir_codegen::compile_hir_to_module;

    /// Compile a single-function program whose body returns `expr`, and
    /// return the codegen result. The function returns `i32` so a leaf
    /// expression of that type type-checks at the LLVM level.
    fn compile_returning(expr: HirExpr) -> Result<(), Vec<CodegenError>> {
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(expr)), Span::dummy())],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::new();
        compile_hir_to_module(&hir, &ctx, "t").map(|_| ())
    }

    /// `HirExprKind::Error` reaching codegen is the dispatcher's central
    /// guard: a valid program never carries an `Error` node, so it must
    /// surface a typed `internal_err`, never a panic or a silent success.
    #[test]
    fn test_dispatch_error_node_returns_internal_err() {
        let err_expr = HirExpr::error(HirNodeId::new(0), Span::dummy(), HirType::I32);
        let result = compile_returning(err_expr);
        let errs = result.expect_err("an Error node must bail out of codegen");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "Error node must produce a typed internal error, got {errs:?}"
        );
    }

    /// `Lambda` is rejected by sema (E0700); the codegen stub fires only
    /// if that check is bypassed. Lock its `internal_err` contract.
    #[test]
    fn test_dispatch_lambda_node_returns_internal_err() {
        let lambda = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Lambda(LambdaId::new(0)),
        );
        let result = compile_returning(lambda);
        let errs = result.expect_err("a Lambda node must bail out of codegen");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "Lambda node must produce a typed internal error, got {errs:?}"
        );
    }

    /// `AsyncBlock` is rejected by sema (E0701); the codegen stub fires
    /// only if that check is bypassed. Lock its `internal_err` contract.
    #[test]
    fn test_dispatch_async_block_node_returns_internal_err() {
        let async_block = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::AsyncBlock(Box::new(HirBlock::new(vec![], Span::dummy()))),
        );
        let result = compile_returning(async_block);
        let errs = result.expect_err("an AsyncBlock node must bail out of codegen");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "AsyncBlock node must produce a typed internal error, got {errs:?}"
        );
    }
}
