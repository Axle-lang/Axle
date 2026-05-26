//! Miscellaneous leaf statements: `synchronized`, `defer`, `free`,
//! `super(...)`, `unset`.
//!
//! Each one is a thin structural wrapper. `Unset` is the only
//! non-trivial case: it names a local by string, so we must resolve
//! the name through `ctx.fn_ctx.scope`. An unknown name drops a
//! `SemanticError::undefined_variable` and the resulting HIR
//! statement becomes an `Error`-payload `Expression` placeholder.
//!
//! `Declaration` (nested function / class / struct inside a block)
//! stays on the error-placeholder path: real HIR assembly for
//! nested items is P.8d's responsibility, once `HirProgram.functions`
//! / `.types` are being populated.

use super::super::ctx::LowerCtx;
use super::super::expr;
use super::super::scope::SymbolKind;
use super::{block, convert_statement};
use crate::error::SemanticError;
use axle_ast::statement::Block as AstBlock;
use axle_ast::{Expression as AstExpression, Statement as AstStatement};
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirStmt, HirStmtKind, HirType};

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
        ctx.err(SemanticError::free_not_pointer(&found, span));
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
    let hir_args = args
        .iter()
        .map(|a| expr::convert_expression(ctx, a))
        .collect();
    // Pre-resolve the base class + ctor at sema time so codegen
    // reads them straight off the HIR instead of re-walking the
    // class_bases / constructors indices for every super(args)
    // site. `None` placeholders are kept for the diagnostic-only
    // path (super(...) outside a derived class — already E0001'd
    // above).
    let (base_class, base_ctor) = resolve_super_target(ctx);
    HirStmt::new(
        HirStmtKind::SuperCall(axle_hir::HirSuperCall {
            args: hir_args,
            base_class,
            base_ctor,
        }),
        span,
    )
}

/// Resolve `(base_class, base_ctor)` for a `super(args)` site.
/// Returns `(None, None)` when the surrounding context has no
/// derived class or no base ctor.
fn resolve_super_target(
    ctx: &super::super::ctx::LowerCtx,
) -> (Option<axle_hir::TypeId>, Option<axle_hir::FunctionId>) {
    let Some(current_class) = ctx.fn_ctx.current_class else {
        return (None, None);
    };
    let Some((_, def)) = ctx.program.types.get(current_class.0 as usize) else {
        return (None, None);
    };
    let base_class = match def {
        axle_hir::HirTypeDef::Class { base, .. } => *base,
        _ => None,
    };
    let Some(base) = base_class else {
        return (None, None);
    };
    // Walk the base chain : the constructor may live on a more
    // distant ancestor if the immediate base inherits one. The
    // codegen lookup walks `constructors` directly on the resolved
    // base ; `method_tables` holds only declared methods so we
    // need to climb until we hit a class with `__ctor` registered.
    let mut probe = Some(base);
    while let Some(c) = probe {
        if let Some(table) = ctx.naming.sigs.method_tables.get(&c) {
            if let Some(entry) = table
                .get(axle_hir::naming::CTOR_NAME)
                .and_then(|v| v.first())
            {
                return (Some(base), Some(entry.function));
            }
        }
        probe = ctx
            .program
            .types
            .get(c.0 as usize)
            .and_then(|(_, d)| match d {
                axle_hir::HirTypeDef::Class { base, .. } => *base,
                _ => None,
            });
    }
    (Some(base), None)
}

pub(crate) fn unset(ctx: &mut LowerCtx, name: &str, span: Span) -> HirStmt {
    match ctx.fn_ctx.scope.lookup(name).cloned() {
        Some(sym) => match sym.kind {
            SymbolKind::Local(id) => HirStmt::new(HirStmtKind::Unset(id), span),
            // Params can't be unset. Mirror the `None =>` recovery
            // path — emit an `Expression(Error)` stub so the HIR
            // shape stays well-formed without a fabricated local id.
            SymbolKind::Param(_) => {
                ctx.err(SemanticError::undefined_variable(name, span));
                let err = HirExpr::error(ctx.alloc_hir_node_id(), span, HirType::Unit);
                HirStmt::new(HirStmtKind::Expression(err), span)
            }
        },
        None => {
            ctx.err(SemanticError::undefined_variable(name, span));
            let err = HirExpr::error(ctx.alloc_hir_node_id(), span, HirType::Unit);
            HirStmt::new(HirStmtKind::Expression(err), span)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::scope::Symbol;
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
    fn unset_known_local_emits_unset() {
        use axle_hir::LocalId;
        let mut ctx = LowerCtx::new();
        ctx.fn_ctx.scope.declare(
            "x".into(),
            Symbol {
                kind: SymbolKind::Local(LocalId::new(3)),
                ty: HirType::I32,
                mutability: axle_ast::Mutability::Mutable,
            },
        );
        let s = unset(&mut ctx, "x", sp());
        let HirStmtKind::Unset(id) = s.kind else {
            panic!();
        };
        assert_eq!(id.0, 3);
        assert!(ctx.errors.is_empty());
    }

    /// Regression: unsetting a param must emit a diagnostic *and*
    /// produce an error-typed Expression stub, not a sentinel
    /// `Unset(Local(0))` node that aliases local 0.
    #[test]
    fn unset_param_emits_expression_error_not_unset_zero() {
        use axle_hir::{HirExprKind, ParamId};
        let mut ctx = LowerCtx::new();
        ctx.fn_ctx.scope.declare(
            "p".into(),
            Symbol {
                kind: SymbolKind::Param(ParamId::new(0)),
                ty: HirType::I32,
                mutability: axle_ast::Mutability::Const,
            },
        );
        let s = unset(&mut ctx, "p", sp());
        assert_eq!(ctx.errors.len(), 1);
        let HirStmtKind::Expression(e) = s.kind else {
            panic!(
                "expected Expression(Error), got {:?}; a `LocalId::new(0)` \
                 sentinel must never be minted on an unresolved name",
                s.kind,
            );
        };
        assert!(matches!(e.kind, HirExprKind::Error));
    }

    #[test]
    fn unset_unknown_name_errors() {
        let mut ctx = LowerCtx::new();
        let s = unset(&mut ctx, "ghost", sp());
        assert!(matches!(s.kind, HirStmtKind::Expression(_)));
        assert_eq!(ctx.errors.len(), 1);
    }
}
