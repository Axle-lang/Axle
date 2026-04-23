//! Miscellaneous leaf statements: `synchronized`, `defer`, `free`,
//! `super(...)`, `unset`.
//!
//! Each one is a thin structural wrapper. `Unset` is the only
//! non-trivial case: it names a local by string, so we must resolve
//! the name through `ctx.scope`. An unknown name drops a
//! `SemanticError::undefined_variable` and the resulting HIR
//! statement becomes an `Error`-payload `Expression` placeholder.
//!
//! `Declaration` (nested function / class / struct inside a block)
//! stays on the error-placeholder path: real HIR assembly for
//! nested items is P.8d's responsibility, once `HirProgram.functions`
//! / `.types` are being populated.

use super::super::ctx::SemaCtx;
use super::super::expr;
use super::super::scope::SymbolKind;
use super::{block, convert_statement};
use crate::error::SemanticError;
use axle_ast::statement::Block as AstBlock;
use axle_ast::{Expression as AstExpression, Statement as AstStatement};
use axle_common::Span;
use axle_hir::{HirExpr, HirStmt, HirStmtKind, HirType};

pub fn synchronized(
    ctx: &mut SemaCtx,
    lock: Option<&AstExpression>,
    body: &AstBlock,
    span: Span,
) -> HirStmt {
    let lock_hir = lock.map(|l| expr::convert_expression(ctx, l));
    let body_hir = block::convert(ctx, body);
    HirStmt::new(
        HirStmtKind::Synchronized(axle_hir::HirSynchronizedStmt{
            lock: lock_hir,
            body: body_hir,
        }),
        span,
    )
}

pub fn defer(ctx: &mut SemaCtx, inner: &AstStatement, span: Span) -> HirStmt {
    let inner_hir = Box::new(convert_statement(ctx, inner));
    HirStmt::new(HirStmtKind::Defer(inner_hir), span)
}

pub fn free(ctx: &mut SemaCtx, value: &AstExpression, span: Span) -> HirStmt {
    let v = expr::convert_expression(ctx, value);
    HirStmt::new(HirStmtKind::Free(v), span)
}

pub fn super_call(ctx: &mut SemaCtx, args: &[AstExpression], span: Span) -> HirStmt {
    let hir_args = args
        .iter()
        .map(|a| expr::convert_expression(ctx, a))
        .collect();
    HirStmt::new(HirStmtKind::SuperCall(axle_hir::HirSuperCall{ args: hir_args }), span)
}

pub fn unset(ctx: &mut SemaCtx, name: &str, span: Span) -> HirStmt {
    match ctx.scope.lookup(name).cloned() {
        Some(sym) => match sym.kind {
            SymbolKind::Local(id) => HirStmt::new(HirStmtKind::Unset(id), span),
            // Params can't be unset. Reviewer S2-002: the previous
            // branch emitted the diagnostic *and* pushed
            // `HirStmtKind::Unset(LocalId::new(0))`, leaking the
            // zero-id sentinel past the diagnostic gate. Mirror the
            // `None =>` recovery path — emit an `Expression(Error)`
            // stub so the HIR shape stays well-formed without a
            // fabricated local id.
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
    use super::*;
    use super::super::super::scope::Symbol;
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_common::NodeId;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn synchronized_with_lock() {
        let mut ctx = SemaCtx::new();
        let lock = Expression::new(ExpressionKind::IntLiteral(1), sp(), NodeId::new(0));
        let s = synchronized(&mut ctx, Some(&lock), &AstBlock::empty(sp()), sp());
        let HirStmtKind::Synchronized(axle_hir::HirSynchronizedStmt{ lock, .. }) = s.kind else {
            panic!();
        };
        assert!(lock.is_some());
    }

    #[test]
    fn free_wraps_expression() {
        let mut ctx = SemaCtx::new();
        let v = Expression::new(ExpressionKind::IntLiteral(7), sp(), NodeId::new(0));
        let s = free(&mut ctx, &v, sp());
        assert!(matches!(s.kind, HirStmtKind::Free(_)));
    }

    #[test]
    fn super_call_forwards_args() {
        let mut ctx = SemaCtx::new();
        let a = Expression::new(ExpressionKind::IntLiteral(1), sp(), NodeId::new(0));
        let s = super_call(&mut ctx, &[a], sp());
        let HirStmtKind::SuperCall(axle_hir::HirSuperCall{ args }) = s.kind else {
            panic!();
        };
        assert_eq!(args.len(), 1);
    }

    #[test]
    fn unset_known_local_emits_unset() {
        use axle_hir::LocalId;
        let mut ctx = SemaCtx::new();
        ctx.scope.declare(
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

    /// Reviewer S2-002 regression: unsetting a param must emit a
    /// diagnostic *and* produce an error-typed Expression stub,
    /// not a sentinel `Unset(Local(0))` node that aliases local 0.
    #[test]
    fn unset_param_emits_expression_error_not_unset_zero() {
        use axle_hir::{HirExprKind, ParamId};
        let mut ctx = SemaCtx::new();
        ctx.scope.declare(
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
                "expected Expression(Error), got {:?}; the old sentinel \
                 LocalId::new(0) path must not fire",
                s.kind,
            );
        };
        assert!(matches!(e.kind, HirExprKind::Error));
    }

    #[test]
    fn unset_unknown_name_errors() {
        let mut ctx = SemaCtx::new();
        let s = unset(&mut ctx, "ghost", sp());
        assert!(matches!(s.kind, HirStmtKind::Expression(_)));
        assert_eq!(ctx.errors.len(), 1);
    }
}
