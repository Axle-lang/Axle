//! Miscellaneous leaf statements: `synchronized`, `defer`, `free`,
//! `super(...)`.
//!
//! Each one is a thin structural wrapper.

use super::{block, convert_statement};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr;
use crate::hir_builder::expr::dispatch::calls;
use axle_ast::statement::Block as AstBlock;
use axle_ast::{Expression as AstExpression, Statement as AstStatement};
use axle_common::limits::MAX_INHERITANCE_DEPTH;
use axle_diagnostics::Span;
use axle_hir::build::NodeBuilder;
use axle_hir::{HirStmt, HirStmtKind, HirType};

pub(crate) fn synchronized(
    ctx: &mut LowerCtx,
    lock: Option<&AstExpression>,
    body: &AstBlock,
    span: Span,
) -> HirStmt {
    let lock_hir = lock.map(|l| expr::convert_expression(ctx, l));
    let body_hir = block::convert(ctx, body);
    HirStmt::new(
        HirStmtKind::Synchronized(axle_hir::HirSynchronizedStmt {
            lock: lock_hir,
            body: body_hir,
        }),
        span,
    )
}

pub(crate) fn defer(ctx: &mut LowerCtx, inner: &AstStatement, span: Span) -> HirStmt {
    let inner_hir = Box::new(convert_statement(ctx, inner));
    HirStmt::new(HirStmtKind::Defer(inner_hir), span)
}

pub(crate) fn free(ctx: &mut LowerCtx, value: &AstExpression, span: Span) -> HirStmt {
    let v = expr::convert_expression(ctx, value);
    // `free(expr)` must take a pointer-like operand. Codegen rejects
    // non-pointer operands as `internal_err` — surfacing the mismatch
    // here gives the user a typed E0001 with their span instead of a
    // codegen-internal trace. `Error` is the post-error placeholder
    // upstream; skip the redundant message.
    if !matches!(v.ty, HirType::Error) && !v.ty.is_freeable() {
        let found = ctx.pretty_type(&v.ty);
        // Anchor the diagnostic on the operand, not the whole `free(...)`
        // statement — matching `throw`'s `v.span` convention so ariadne
        // underlines the offending expression precisely.
        ctx.err(SemanticError::free_not_pointer(&found, v.span));
    }
    HirStmt::new(HirStmtKind::Free(v), span)
}

pub(crate) fn super_call(ctx: &mut LowerCtx, args: &[AstExpression], span: Span) -> HirStmt {
    // `super(...)` must live inside a method or constructor of a
    // derived class (the body lowerer pins `current_class` for each
    // such body, and `with_self` injects `current_self_param`). A
    // free function / non-class context has neither pinned —
    // surface a typed diagnostic before codegen reaches its own
    // `unsupported(...)` path.
    if ctx.fn_ctx.current_class.is_none() || ctx.fn_ctx.current_self_param.is_none() {
        let found = if ctx.fn_ctx.current_class.is_none() {
            "free function (no enclosing class)"
        } else {
            "method without `self` binding"
        };
        ctx.err(SemanticError::super_call_outside_method(found, span));
    }
    let mut hir_args: Vec<axle_hir::HirExpr> = args
        .iter()
        .map(|a| expr::convert_expression(ctx, a))
        .collect();
    // Pre-resolve the base ctor at sema time so codegen reads it
    // straight off the HIR instead of re-walking the `constructors`
    // index for every super(args) site. `None` is kept for the
    // diagnostic-only path (super(...) outside a derived class —
    // already E0001'd above).
    let base_ctor = resolve_super_target(ctx);
    // Validate args against the base ctor (when known) — this also
    // wraps mismatched numeric args with the canonical
    // `wrap_implicit_widening` cast so codegen doesn't need a
    // separate boundary backstop. `super_call_outside_method` paths
    // hit `base_ctor = None` and skip the check, deferring to the
    // diagnostic emitted above.
    if let Some(ctor_fid) = base_ctor {
        // The base ctor's param list includes the implicit `self` at
        // index 0; `super(args)` only supplies the trailing user
        // args, so slice them in via a one-shot wrapper that
        // sidesteps the `skip(1)` rule baked into
        // `check_call_signature`'s arity comparison.
        super_arg_check(ctx, ctor_fid, &mut hir_args, span);
    }
    HirStmt::new(
        HirStmtKind::SuperCall(axle_hir::HirSuperCall {
            args: hir_args,
            base_ctor,
        }),
        span,
    )
}

/// Validate `super(args)` against the base ctor signature, skipping
/// the implicit `self` slot at index 0 and routing each user arg
/// through `wrap_implicit_widening` so width-mismatched numerics
/// land as `HirCast` rather than raw under-typed values. Arity
/// mismatches emit E0006 mirroring `check_call_signature`'s
/// behaviour on free-function calls.
fn super_arg_check(
    ctx: &mut LowerCtx,
    base_ctor: axle_hir::FunctionId,
    args: &mut [axle_hir::HirExpr],
    call_span: Span,
) {
    let Some(func) = ctx.program.functions.get(base_ctor.0 as usize) else {
        return;
    };
    // Skip `self` at index 0 — `super(args)` only carries the
    // trailing user params, just like `check_ctor_signature_on` in
    // `expr::mem::ctor_check`.
    let param_types: Vec<axle_hir::HirType> =
        func.params.iter().skip(1).map(|p| p.ty.clone()).collect();
    if param_types.len() != args.len() {
        ctx.err(SemanticError::wrong_argument_count(
            param_types.len(),
            args.len(),
            call_span,
        ));
        return;
    }
    for (arg, pty) in args.iter_mut().zip(param_types.iter()) {
        if !ctx.is_assignable_in(
            &arg.ty,
            pty,
            crate::assignability::AssignContext::CallArgument,
        ) {
            ctx.err_argument_mismatch(&arg.ty, pty, arg.span);
            continue;
        }
        calls::wrap_implicit_widening(ctx.node_ids(), arg, pty);
    }
}

/// Resolve the base-class constructor for a `super(args)` site.
/// Returns `None` when the surrounding context has no derived class or
/// no base ctor is registered anywhere up the base chain.
fn resolve_super_target(ctx: &crate::hir_builder::ctx::LowerCtx) -> Option<axle_hir::FunctionId> {
    let current_class = ctx.fn_ctx.current_class?;
    let (_, def) = ctx.program.types.get(current_class.0 as usize)?;
    let base = match def {
        axle_hir::HirTypeDef::Class { base, .. } | axle_hir::HirTypeDef::Exception { base, .. } => {
            *base
        }
        _ => None,
    }?;
    // Walk the base chain : the constructor may live on a more
    // distant ancestor if the immediate base inherits one. The
    // codegen lookup walks `constructors` directly on the resolved
    // base ; `method_tables` holds only declared methods so we
    // need to climb until we hit a class with `__ctor` registered.
    // Exception roots synthesise a real `__ctor` (see
    // `stdlib_class::register::register_exception_ctor`), so a user
    // exception's `super(message)` resolves the base `Exception` ctor
    // through the same `CTOR_NAME` probe as a hand-written class base.
    // Bound the climb by `MAX_INHERITANCE_DEPTH`, the same cap the sibling
    // base-chain walks (`inheritance_check::chain_revisits_self`,
    // `field_layouts::ensure_layout`) use. An inheritance cycle is diagnosed
    // as E0032 but that pass never severs the cyclic `base` link, and body
    // lowering (where `super(...)` is reached) still runs on the malformed
    // program — without the cap this loop spins forever instead of bottoming
    // out on the already-rejected cycle.
    let mut probe = Some(base);
    let mut depth = 0;
    while let Some(c) = probe {
        if depth > MAX_INHERITANCE_DEPTH {
            return None;
        }
        depth += 1;
        if let Some(table) = ctx.naming.sigs.method_tables.get(&c) {
            if let Some(entry) = table
                .get(axle_hir::naming::CTOR_NAME)
                .and_then(|v| v.first())
            {
                return Some(entry.function);
            }
        }
        probe = ctx
            .program
            .types
            .get(c.0 as usize)
            .and_then(|(_, d)| match d {
                axle_hir::HirTypeDef::Class { base, .. }
                | axle_hir::HirTypeDef::Exception { base, .. } => *base,
                _ => None,
            });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_common::NodeId;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn synchronized_with_lock() {
        let mut ctx = LowerCtx::new();
        let lock = Expression::new(ExpressionKind::IntLiteral(1), sp(), NodeId::new(0));
        let s = synchronized(&mut ctx, Some(&lock), &AstBlock::empty(sp()), sp());
        let HirStmtKind::Synchronized(axle_hir::HirSynchronizedStmt { lock, .. }) = s.kind else {
            panic!();
        };
        assert!(lock.is_some());
    }

    #[test]
    fn free_wraps_expression() {
        let mut ctx = LowerCtx::new();
        let v = Expression::new(ExpressionKind::IntLiteral(7), sp(), NodeId::new(0));
        let s = free(&mut ctx, &v, sp());
        assert!(matches!(s.kind, HirStmtKind::Free(_)));
    }

    #[test]
    fn free_non_pointer_emits_diagnostic() {
        // `free(7)` on a non-pointer-like operand must surface a typed
        // diagnostic here, not defer to a codegen internal error.
        let mut ctx = LowerCtx::new();
        let v = Expression::new(ExpressionKind::IntLiteral(7), sp(), NodeId::new(0));
        let _ = free(&mut ctx, &v, sp());
        assert!(
            !ctx.errors.is_empty(),
            "free of a non-pointer operand must emit a diagnostic"
        );
        assert!(
            ctx.errors.iter().any(|e| e.message.contains("pointer")),
            "the diagnostic must mention the pointer-like requirement, got {:?}",
            ctx.errors
        );
    }

    #[test]
    fn super_call_forwards_args() {
        let mut ctx = LowerCtx::new();
        let a = Expression::new(ExpressionKind::IntLiteral(1), sp(), NodeId::new(0));
        let s = super_call(&mut ctx, &[a], sp());
        let HirStmtKind::SuperCall(axle_hir::HirSuperCall { args, .. }) = s.kind else {
            panic!();
        };
        assert_eq!(args.len(), 1);
    }

    #[test]
    fn super_call_outside_method_emits_diagnostic() {
        // A bare `LowerCtx` has no `current_class` / `current_self_param`,
        // so `super(...)` is outside any method — a typed diagnostic must
        // fire instead of deferring to codegen's `unsupported` path.
        let mut ctx = LowerCtx::new();
        let _ = super_call(&mut ctx, &[], sp());
        assert!(
            !ctx.errors.is_empty(),
            "super() outside a method must emit a diagnostic"
        );
        assert!(
            ctx.errors
                .iter()
                .any(|e| e.message.contains("free function") || e.message.contains("class")),
            "the diagnostic must explain the missing class context, got {:?}",
            ctx.errors
        );
    }
}
