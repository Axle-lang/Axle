//! HIR expression dispatcher: a pure `match HirExprKind` router.
//!
//! Every variant routes to a focused lowerer in a sibling module ([`ops`],
//! [`mem`], [`aggregates`], [`casts`], …) or, for leaves, to `expr::leaves`. It
//! emits no IR.

use axle_hir::expr::{HirExpr, HirExprKind};

use axle_codegen_llvm_kernel::ir::Value;

use super::{
    aggregates, allocation, assignment, calls, casts, concurrency, control, fn_value, layout_query,
    leaves, logic, match_expr, mem, ops, payload_lowerers, range_value, refcount, rtti, strings,
    stubs, ProgramCodegen,
};
use crate::alloc::transitions;
use crate::attribution::{mark, note, recording};
use crate::closures;
use crate::error::{internal_err, msg, CodegenError};

/// Lowers a [`HirExpr`] into an LLVM value.
///
/// Observed when, and only when, an [`attribution`](crate::attribution)
/// recorder is live on this thread, so the node that produced each emitted SSA
/// value can be named afterwards.
///
/// The observation reads the builder's position and emits nothing: the module
/// is byte-identical with the recorder on.
pub(crate) fn lower<'ctx, 'hir>(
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

/// The routing table: one arm per [`HirExprKind`], no wildcard, so a new
/// variant breaks the build here.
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
        HirExprKind::StringLiteral(id) => leaves::string_literal::lower(cg, *id),
        HirExprKind::NullLiteral => leaves::literals::lower_null(cg),

        HirExprKind::Local(id) => leaves::locals::load_local(cg, *id),
        HirExprKind::Param(id) => leaves::locals::load_param(cg, *id),

        // Top-level `let`/`const` globals are compile-time constants stamped on
        // the `HirGlobal`; a read materialises the constant inline.
        HirExprKind::Global(id) => leaves::globals::load_global(cg, *id),

        HirExprKind::ArithBinary(b) => ops::arith(cg, b, &expr.ty),
        HirExprKind::CmpBinary(b) => ops::cmp(cg, b),
        HirExprKind::BitBinary(b) => ops::bit(cg, b, &expr.ty),
        HirExprKind::Unary(u) => ops::unary(cg, u, &expr.ty),
        HirExprKind::LogicBinary(b) => logic::logic(cg, b),

        HirExprKind::Call(c) => calls::lower_call(
            cg,
            &c.target,
            calls::CallOperands {
                args: &c.args,
                result_ty: &expr.ty,
                effect: &c.effect,
            },
        ),

        HirExprKind::Assign(a) => assignment::assign(cg, a, &expr.ty),
        HirExprKind::Compound(c) => assignment::compound(cg, c, &expr.ty),
        HirExprKind::IncDec(d) => assignment::inc_dec(cg, d, &expr.ty),
        HirExprKind::AddrOf(inner) => assignment::addr_of(cg, inner),
        HirExprKind::Deref(inner) => assignment::deref(cg, inner, &expr.ty),

        HirExprKind::Ternary(c) => control::lower_diamond(cg, c, &expr.ty),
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
            count_proof,
            data_init,
        } => aggregates::array_repeat(
            cg,
            value,
            count,
            aggregates::ArrayRepeatPlan {
                strategy: *strategy,
                fill_byte: *fill_byte,
                content: aggregates::InitialContent::from_uninit_ok(*uninit_ok),
                layout: aggregates::BufferLayout::from_headered(*headered),
                count_proof: **count_proof,
                data_init: *data_init,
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

        HirExprKind::Field(f) => mem::field(cg, f, &expr.ty),

        // `?.` is a null-guard diamond: null yields null, else GEP + load.
        HirExprKind::SafeField(f) => mem::safe_field(cg, f, &expr.ty),
        HirExprKind::Index(i) => payload_lowerers::index(cg, i, &expr.ty),
        HirExprKind::ArrayLen(l) => mem::array_len(cg, l),
        HirExprKind::StructInit(s) => mem::struct_init(cg, s.ty, &s.fields),
        HirExprKind::HeapAlloc(a) => allocation::heap_alloc(cg, allocation::AllocSite::new(a)),
        HirExprKind::StackAlloc(a) => allocation::stack_alloc(cg, allocation::AllocSite::new(a)),
        HirExprKind::ArenaAlloc(a) => payload_lowerers::arena_alloc(cg, a),
        HirExprKind::SharedAlloc(a) => allocation::shared_alloc(cg, allocation::AllocSite::new(a)),
        HirExprKind::NewArray(m) => payload_lowerers::new_array(cg, m),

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
            last_drop,
        } => refcount::refcount_dec(cg, *class_id, *atomicity, *nullability, *last_drop, inner),
        HirExprKind::ShareOwned(inner) => transitions::emit_share_owned(cg, inner, &expr.ty),
        HirExprKind::TryUnwrapShared(u) => transitions::emit_try_unwrap(cg, u, &expr.ty),
        HirExprKind::Downgrade(inner) => transitions::emit_downgrade(cg, inner),
        HirExprKind::UpgradeWeak(inner) => transitions::emit_upgrade(cg, inner),
        HirExprKind::WeakDec(inner) => transitions::emit_weak_dec(cg, inner),

        HirExprKind::RangeBinary(r) => range_value::range_binary(cg, r, &expr.ty),
        HirExprKind::StringConcat { parts } => strings::string_concat(cg, parts),

        HirExprKind::Spawn(spawn) => concurrency::spawn_expr(cg, spawn),
        HirExprKind::AsyncBlock(b) => stubs::async_block(cg, b),
        HirExprKind::Await(a) => {
            concurrency::await_expr(cg, &a.future, &expr.ty, a.unwind.replay())
        }
        HirExprKind::HandleIsDone(handle) => concurrency::handle_is_done(cg, handle),
        HirExprKind::HandleIsAlive(handle) => concurrency::handle_is_alive(cg, handle),
        HirExprKind::AwaitTimeout(at) => {
            concurrency::await_timeout(cg, &at.future, &at.millis, &expr.ty, at.unwind.replay())
        }
        HirExprKind::CoroCreate(cc) => concurrency::coro_create(cg, cc),
        HirExprKind::JoinCreate(jc) => concurrency::join_create(cg, jc),

        HirExprKind::TypeCheck(t) => rtti::type_check(cg, &t.expr, t.against),

        HirExprKind::Match(m) => match_expr::match_expr(cg, m, &expr.ty),

        // Sema resolves `match type` entirely; a residual one means resolution
        // was skipped.
        HirExprKind::MatchType(_) => Err(internal_err(msg::MATCH_TYPE_REACHED_CODEGEN)),

        // Sema hoists a non-capturing lambda to a top-level function and rewrites
        // it to `FnValue`; a surviving `Lambda` was rejected.
        HirExprKind::Lambda(_) => stubs::lambda(cg),

        // The fat `{ code, null_env }` struct; `fn_value` builds the env-leading
        // code pointer, with an adapter for a bare named fn.
        HirExprKind::FnValue(fid) => fn_value::lower(cg, *fid, &expr.ty),

        // A capturing closure: the environment (each capture read in this frame)
        // and the fat `{ code, env }` value.
        HirExprKind::Closure(c) => closures::lower_closure(cg, c),

        // Inside a hoisted body: the i-th capture out of the trailing env parameter.
        HirExprKind::EnvCapture(i) => closures::lower_env_capture(cg, *i),

        HirExprKind::NullCoalesce(nc) => control::null_coalesce(cg, nc, &expr.ty),

        HirExprKind::Error => Err(internal_err(msg::HIR_ERROR_REACHED_CODEGEN)),
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LambdaId, LocalId, ParamId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::compile_hir_to_module;
    use crate::error::CodegenError;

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

    /// `Lambda` is rejected by sema (E0700); the codegen stub fires only if that
    /// check is bypassed.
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

    /// `AsyncBlock` is rejected by sema (E0701); the codegen stub fires only if
    /// that check is bypassed.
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

    /// A read of a local no binding declared is refused as an internal error: a
    /// silent default would hide a sema table that lost the binding.
    #[test]
    fn test_dispatch_undeclared_local_read_is_internal_err() {
        let read = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(9)),
        );
        let errs = compile_returning(read)
            .expect_err("a read of an undeclared local must bail out of codegen");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "undeclared local must produce a typed internal error, got {errs:?}"
        );
    }

    /// A read of a parameter the signature does not declare is refused the same way.
    #[test]
    fn test_dispatch_undeclared_param_read_is_internal_err() {
        let read = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(4)),
        );
        let errs = compile_returning(read)
            .expect_err("a read of an undeclared parameter must bail out of codegen");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "undeclared parameter must produce a typed internal error, got {errs:?}"
        );
    }

    /// An `Error` operand nested inside a binary op still surfaces as the internal
    /// error, not as an arithmetic over a placeholder.
    #[test]
    fn test_dispatch_error_operand_inside_arithmetic_is_internal_err() {
        let sum = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
                div: Default::default(),
                signedness: axle_hir_core::ty::ScalarSignedness::default(),
                op: axle_hir_core::ops::ArithOp::Add,
                lhs: Box::new(HirExpr::error(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                )),
                rhs: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::IntLiteral(1),
                )),
                unified_ty: HirType::I32,
                exactness: Default::default(),
            }),
        );
        let errs = compile_returning(sum).expect_err("an Error operand must bail out of codegen");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "an Error operand must produce a typed internal error, got {errs:?}"
        );
    }
}
