//! `throw`, `try/catch`, `try(resources)` — exception-related
//! statements.
//!
//! `throw` is a one-to-one wrapper. `try/catch` walks the try body
//! plus each catch clause; each clause allocates a fresh `LocalId`
//! for the exception variable and registers it in the catch body's
//! scope. `try(resources)` allocates a local per resource, same
//! idea.

use super::super::ctx::LowerCtx;
use super::super::expr;
use super::super::scope::{Symbol, SymbolKind};
use super::super::types::resolve_type;
use super::block;
use crate::error::SemanticError;
use axle_ast::statement::{Block as AstBlock, CatchClause, ResourceDecl};
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirCatchClause, HirResourceDecl, HirStmt, HirStmtKind, HirType};

pub fn throw(ctx: &mut LowerCtx, value: &AstExpression, span: Span) -> HirStmt {
    let v = expr::convert_expression(ctx, value);
    // `throw` only makes sense for a throwable object — in practice
    // a `new SomeException(...)` producing `HeapOwned<User>`. Codegen
    // requires a pointer for the `__axle_throw` runtime stub; reject
    // non-pointer throws at sema so compilation stops cleanly on the
    // source line. `Error`-typed operands skip the check since the
    // inner expression already produced a diagnostic.
    if !matches!(v.ty, HirType::Error) && !v.ty.is_pointer_like() {
        let found = ctx.pretty_type(&v.ty);
        ctx.err(SemanticError::throw_not_throwable(&found, v.span));
    }
    HirStmt::new(HirStmtKind::Throw(v), span)
}

pub fn try_catch(
    ctx: &mut LowerCtx,
    try_block: &AstBlock,
    catches: &[CatchClause],
    span: Span,
) -> HirStmt {
    let try_hir = block::convert(ctx, try_block);
    let hir_catches = catches.iter().map(|c| lower_catch(ctx, c)).collect();
    HirStmt::new(
        HirStmtKind::TryCatch(axle_hir::HirTryCatchStmt {
            try_block: try_hir,
            catches: hir_catches,
        }),
        span,
    )
}

pub fn try_resources(
    ctx: &mut LowerCtx,
    resources: &[ResourceDecl],
    body: &AstBlock,
    span: Span,
) -> HirStmt {
    ctx.scope.push();
    // Push a fresh `bounds_scope` frame too, mirroring `block` /
    // `if_stmt` / loops. Without this, any range bound inferred inside
    // the resource body (e.g. via `bounds::propagate_from_condition`)
    // would leak out into the enclosing scope.
    ctx.bounds_scope.push();
    let hir_resources: Vec<HirResourceDecl> =
        resources.iter().map(|r| lower_resource(ctx, r)).collect();
    // Lower the body without an extra scope push: the resource
    // bindings must remain visible inside it.
    let stmts = body
        .statements
        .iter()
        .map(|s| super::convert_statement(ctx, s))
        .collect();
    let body_hir = axle_hir::HirBlock::new(stmts, body.span);
    ctx.bounds_scope.pop();
    ctx.scope.pop();
    HirStmt::new(
        HirStmtKind::TryResources(axle_hir::HirTryResourcesStmt {
            resources: hir_resources,
            body: body_hir,
        }),
        span,
    )
}

fn lower_catch(ctx: &mut LowerCtx, c: &CatchClause) -> HirCatchClause {
    let exc_ty = resolve_type(ctx, &c.exception_type, c.span);
    let local = ctx.alloc_local_id();
    ctx.scope.push();
    ctx.scope.declare(
        c.variable_name.clone(),
        Symbol {
            kind: SymbolKind::Local(local),
            ty: exc_ty.clone(),
            mutability: axle_ast::Mutability::Mutable,
        },
    );
    let body = block::convert(ctx, &c.body);
    ctx.scope.pop();
    HirCatchClause {
        exception_type: exc_ty,
        variable: local,
        variable_name: c.variable_name.clone(),
        body,
        span: c.span,
    }
}

fn lower_resource(ctx: &mut LowerCtx, r: &ResourceDecl) -> HirResourceDecl {
    let ty = resolve_type(ctx, &r.resource_type, r.span);
    let init = expr::convert_expression(ctx, &r.initializer);
    let local = ctx.alloc_local_id();
    ctx.scope.declare(
        r.name.clone(),
        Symbol {
            kind: SymbolKind::Local(local),
            ty: ty.clone(),
            mutability: axle_ast::Mutability::Mutable,
        },
    );
    HirResourceDecl {
        local,
        name: r.name.clone(),
        ty,
        init,
        span: r.span,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::types::AxleType;
    use axle_common::NodeId;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn throw_wraps_expression() {
        // `throw 1` still builds a HIR node — we don't stop compilation
        // — but sema records a type-mismatch diagnostic (see
        // `throw_primitive_emits_diagnostic`).
        let mut ctx = LowerCtx::new();
        let v = Expression::new(ExpressionKind::IntLiteral(1), sp(), NodeId::new(0));
        let s = throw(&mut ctx, &v, sp());
        assert!(matches!(s.kind, HirStmtKind::Throw(_)));
    }

    /// A non-pointer-like throw operand must produce a sema
    /// diagnostic rather than crashing codegen.
    #[test]
    fn throw_primitive_emits_diagnostic() {
        let mut ctx = LowerCtx::new();
        let v = Expression::new(ExpressionKind::IntLiteral(1), sp(), NodeId::new(0));
        let _ = throw(&mut ctx, &v, sp());
        assert_eq!(ctx.errors.len(), 1);
        assert!(
            ctx.errors[0].message.contains("throwable"),
            "expected throwable-object error, got: {}",
            ctx.errors[0].message
        );
    }

    #[test]
    fn try_catch_binds_exception_in_catch_body_only() {
        let mut ctx = LowerCtx::new();
        let catch = CatchClause {
            exception_type: AxleType::Named {
                name: "Error".into(),
                generic_args: vec![],
            },
            variable_name: "e".into(),
            body: AstBlock::empty(sp()),
            span: sp(),
        };
        let s = try_catch(&mut ctx, &AstBlock::empty(sp()), &[catch], sp());
        let HirStmtKind::TryCatch(axle_hir::HirTryCatchStmt { catches, .. }) = s.kind else {
            panic!();
        };
        assert_eq!(catches.len(), 1);
        assert_eq!(catches[0].variable_name, "e");
        // Outside the clause, `e` must not be visible.
        assert!(ctx.scope.lookup("e").is_none());
    }

    #[test]
    fn try_resources_keeps_bindings_visible_in_body() {
        let mut ctx = LowerCtx::new();
        let r = ResourceDecl {
            name: "f".into(),
            resource_type: AxleType::I32,
            initializer: Expression::new(ExpressionKind::IntLiteral(0), sp(), NodeId::new(0)),
            span: sp(),
        };
        let s = try_resources(&mut ctx, &[r], &AstBlock::empty(sp()), sp());
        let HirStmtKind::TryResources(axle_hir::HirTryResourcesStmt { resources, .. }) = s.kind
        else {
            panic!();
        };
        assert_eq!(resources.len(), 1);
        assert_eq!(resources[0].name, "f");
        // Out of the `try` scope now.
        assert!(ctx.scope.lookup("f").is_none());
    }

    /// BUG-7 regression: `try_resources` must push and pop a
    /// `bounds_scope` frame around its body. Without it, range
    /// constraints inferred inside the body would leak into the
    /// enclosing scope (asymmetry vs `block` / `if` / `while` /
    /// `for_loop` / `for_of` / `for_in`).
    #[test]
    fn try_resources_preserves_bounds_scope_depth() {
        let mut ctx = LowerCtx::new();
        let depth_before = ctx.bounds_scope.frame_count();
        let r = ResourceDecl {
            name: "f".into(),
            resource_type: AxleType::I32,
            initializer: Expression::new(ExpressionKind::IntLiteral(0), sp(), NodeId::new(0)),
            span: sp(),
        };
        let _ = try_resources(&mut ctx, &[r], &AstBlock::empty(sp()), sp());
        let depth_after = ctx.bounds_scope.frame_count();
        assert_eq!(
            depth_before, depth_after,
            "bounds_scope frame count must be balanced across try_resources"
        );
    }
}
