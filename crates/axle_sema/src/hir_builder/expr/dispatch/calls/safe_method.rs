//! `object?.method(args)` — null-guarded method call (the safe-call
//! sibling of `object.method(args)`).
//!
//! Desugars to a block that binds the receiver to a temp (so it is
//! evaluated exactly once) and a ternary that yields `null` when the
//! temp is `null`, otherwise the resolved call:
//!
//! ```text
//! { let recv = object;
//!   (recv == null) ? null : recv.method(args) }
//! ```
//!
//! No new HIR variant / codegen: it reuses the nullable ternary and the
//! ordinary method dispatch (which peels the nullable receiver for
//! resolution). The result type is the method's return type made
//! nullable (`R | null`) — pointer-shaped and value-primitive `R` alike,
//! the latter materialised as the tagged `{ i1, R }` struct by the
//! ternary-branch nullable coercion in `expr::diamond`.

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::leaves::literals;
use crate::hir_builder::scope::{Symbol, SymbolKind};
use axle_ast::{Expression as AstExpression, ExpressionKind as AstKind, NodeId};
use axle_common::lang::Mutability;
use axle_diagnostics::Span;
use axle_hir::{
    CmpOp, HirBlock, HirCmpBinary, HirConditional, HirExpr, HirExprKind, HirLocal, HirStmt,
    HirStmtKind, HirType, HirVariableDecl,
};

pub(crate) fn safe_method_call(
    ctx: &mut LowerCtx,
    object: &AstExpression,
    method: &str,
    method_span: Span,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let recv = convert_expression(ctx, object);
    if matches!(recv.ty, HirType::Error) {
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Unit);
    }
    let recv_ty = recv.ty.clone();

    // Bind the receiver to a unique temp — read once for the null test
    // and once as the call receiver, but evaluated a single time.
    let tmp = ctx.alloc_local_id();
    let tmp_name = format!("safe$recv${}", tmp.0);
    ctx.fn_ctx.current_locals.push(HirLocal {
        id: tmp,
        name: tmp_name.clone(),
        ty: recv_ty.clone(),
        span,
        ..Default::default()
    });
    ctx.fn_ctx.scope.declare(
        tmp_name.clone(),
        Symbol {
            kind: SymbolKind::Local(tmp),
            ty: recv_ty.clone(),
            mutability: Mutability::Mutable,
        },
    );
    let tmp_decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: tmp,
            name: tmp_name.clone(),
            ty: recv_ty.clone(),
            init: Some(recv),
            mutability: Mutability::Mutable,
        }),
        span,
    );

    // Resolve the call against the temp; `method_call` peels the nullable
    // receiver. The synthetic identifier resolves by name in scope.
    let recv_ast = AstExpression::new(AstKind::Identifier(tmp_name), object.span, NodeId::new(0));
    let call_hir = super::method::method_call(ctx, &recv_ast, method, method_span, args, span);
    if matches!(call_hir.ty, HirType::Error) {
        return ctx.make_error(span, HirType::Unit);
    }
    let r_ty = call_hir.ty.clone();
    let result_ty = match &r_ty {
        HirType::Nullable(_) => r_ty.clone(),
        other => HirType::Nullable(Box::new(other.clone())),
    };

    // cond: recv == null
    let recv_read = ctx.make_expr(span, recv_ty, HirExprKind::Local(tmp));
    let null_lit = literals::null_literal(ctx, span);
    let cond = ctx.make_expr(
        span,
        HirType::Bool,
        HirExprKind::CmpBinary(HirCmpBinary {
            op: CmpOp::Eq,
            lhs: Box::new(recv_read),
            rhs: Box::new(null_lit),
            // Inert for the pointer/null compare path codegen takes here.
            unified_ty: HirType::Bool,
        }),
    );
    let then_e = literals::null_literal(ctx, span);
    let ternary = ctx.make_expr(
        span,
        result_ty.clone(),
        HirExprKind::Ternary(HirConditional {
            cond: Box::new(cond),
            then_expr: Box::new(then_e),
            else_expr: Box::new(call_hir),
        }),
    );
    ctx.make_expr(
        span,
        result_ty,
        HirExprKind::Block(Box::new(HirBlock::with_result(
            vec![tmp_decl],
            ternary,
            span,
        ))),
    )
}
