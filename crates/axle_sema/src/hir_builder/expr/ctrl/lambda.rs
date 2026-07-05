//! `(params) => body` and `async (params) => body`.
//!
//! A lambda's body is compiled into a `HirLambda` that lives on
//! `HirProgram.lambdas`; the expression node itself is just
//! `HirExprKind::Lambda(LambdaId)`. The lambda body uses the same
//! machinery as a regular function — we push a fresh scope frame
//! for the parameters, walk the body, then pop. The current outer
//! function's locals buffer is not touched: locals declared
//! *inside* the lambda end up on the lambda's own local list, which
//! stays empty because `block::convert` does not track per-scope
//! locals separately.

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::scope::{Symbol, SymbolKind};
use crate::hir_builder::stmt::block;
use crate::hir_builder::types::resolve_type;
use axle_ast::expression::{LambdaBody, LambdaParam};
use axle_diagnostics::Span;
use axle_hir::{
    FunctionSig, HirBlock, HirExpr, HirExprKind, HirLambda, HirParameter, HirType, LambdaId,
};

pub(crate) fn check(
    ctx: &mut LowerCtx,
    params: &[LambdaParam],
    body: &LambdaBody,
    is_async: bool,
    span: Span,
) -> HirExpr {
    // A lambda has its own (inferred) return type, so the enclosing
    // function's pinned return type must not leak into its body — otherwise a
    // `return <primitive>;` inside the lambda would be boxed against the outer
    // trait return slot (primitive→trait coercion). Cleared for the body walk
    // and restored after.
    let prev_return = ctx.fn_ctx.current_return_type.take();
    let (hir_params, hir_body, return_type) = ctx.with_scope(|ctx| {
        let hir_params = lower_params(ctx, params, span);
        let (hir_body, return_type) = lower_body(ctx, body);
        (hir_params, hir_body, return_type)
    });
    ctx.fn_ctx.current_return_type = prev_return;

    let param_types: Vec<HirType> = hir_params.iter().map(|p| p.ty.clone()).collect();
    let lambda = HirLambda {
        id: LambdaId::new(0),
        params: hir_params,
        return_type: return_type.clone(),
        body: hir_body,
        is_async,
        span,
    };
    let id = ctx.program.push_lambda(lambda);

    // Non-async lambdas get a real function signature so `let f =
    // (x: i32) => x + 1; f(42)` sees the lambda as a first-class
    // function value. Async lambdas wrap the return type in
    // `Future`.
    let ty = if is_async {
        HirType::Future(Box::new(return_type))
    } else {
        HirType::Function(FunctionSig {
            params: param_types,
            return_type: Box::new(return_type),
            is_async: false,
            is_variadic: false,
        })
    };
    ctx.make_expr(span, ty, HirExprKind::Lambda(id))
}

fn lower_params(ctx: &mut LowerCtx, params: &[LambdaParam], span: Span) -> Vec<HirParameter> {
    params
        .iter()
        .map(|p| {
            // An untyped lambda parameter (`(x, y) => …`) has no
            // annotation to resolve. It poisons to `Error` (the deferred
            // type), not `Unit`: a lambda is rejected wholesale by
            // `unsupported_features` (E0700), and `Error` operands defer
            // the arithmetic operand check so a body like `x + y` does not
            // masking-fire a spurious void-operand diagnostic (E0001)
            // ahead of the real E0700.
            let ty = p
                .param_type
                .as_ref()
                .map(|t| resolve_type(ctx, t, span))
                .unwrap_or(HirType::Error);
            let id = ctx.alloc_param_id();
            ctx.fn_ctx.scope.declare(
                p.name.clone(),
                Symbol {
                    kind: SymbolKind::Param(id),
                    ty: ty.clone(),
                    mutability: axle_ast::Mutability::Mutable,
                },
            );
            HirParameter::new(id, p.name.clone(), ty, Default::default(), span)
        })
        .collect()
}

fn lower_body(ctx: &mut LowerCtx, body: &LambdaBody) -> (HirBlock, HirType) {
    match body {
        LambdaBody::Expression(e) => {
            let hir_expr = convert_expression(ctx, e);
            let ty = hir_expr.ty.clone();
            let span = hir_expr.span;
            let block = HirBlock::with_result(vec![], hir_expr, span);
            (block, ty)
        }
        LambdaBody::Block(b) => {
            let hb = block::convert(ctx, b);
            // A block-bodied lambda yields its trailing-result
            // expression's type (like `block_expr` / the expression-body
            // arm); a block with no trailing result yields `Unit`.
            let ty = hb
                .result
                .as_ref()
                .map(|r| r.ty.clone())
                .unwrap_or(HirType::Unit);
            (hb, ty)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::statement::Block as AstBlock;
    use axle_ast::types::AxleType;
    use axle_common::NodeId;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn expression_body_produces_block_with_result() {
        let mut ctx = LowerCtx::new();
        let body_expr = Expression::new(ExpressionKind::IntLiteral(1), sp(), NodeId::new(0));
        let body = LambdaBody::Expression(Box::new(body_expr));
        let params = vec![LambdaParam {
            name: "x".into(),
            param_type: Some(AxleType::I32),
        }];
        let e = check(&mut ctx, &params, &body, false, sp());
        let HirExprKind::Lambda(id) = e.kind else {
            panic!();
        };
        // The pushed lambda must have its body carry a `result`
        // expression (invariant I11).
        let lambda = &ctx.program.lambdas[id.0 as usize];
        assert!(lambda.body.result.is_some());
        assert_eq!(lambda.params.len(), 1);
    }

    #[test]
    fn block_body_lambda_has_no_result() {
        let mut ctx = LowerCtx::new();
        let body = LambdaBody::Block(AstBlock::empty(sp()));
        let e = check(&mut ctx, &[], &body, false, sp());
        let HirExprKind::Lambda(id) = e.kind else {
            panic!();
        };
        let lambda = &ctx.program.lambdas[id.0 as usize];
        assert!(lambda.body.result.is_none());
    }

    #[test]
    fn block_body_lambda_return_type_matches_trailing_expr() {
        // `() => { 1 }` — a block whose trailing expression is an i32
        // must type the lambda's return as `i32`, not `Unit`.
        use axle_ast::statement::{Statement, StatementKind};
        let mut ctx = LowerCtx::new();
        let tail = Statement::new(
            StatementKind::Expression(Expression::new(
                ExpressionKind::IntLiteral(1),
                sp(),
                NodeId::new(0),
            )),
            sp(),
            NodeId::new(0),
        );
        let body = LambdaBody::Block(AstBlock::new(vec![tail], sp()));
        let e = check(&mut ctx, &[], &body, false, sp());
        let HirType::Function(sig) = e.ty else {
            panic!("expected Function sig, got {:?}", e.ty);
        };
        assert_eq!(
            *sig.return_type,
            HirType::I32,
            "block-bodied lambda must adopt its trailing-result type"
        );
    }

    #[test]
    fn async_lambda_has_async_future_type() {
        let mut ctx = LowerCtx::new();
        let body_expr = Expression::new(ExpressionKind::IntLiteral(0), sp(), NodeId::new(0));
        let body = LambdaBody::Expression(Box::new(body_expr));
        let e = check(&mut ctx, &[], &body, true, sp());
        let HirType::Future(inner) = e.ty else {
            panic!("expected Future");
        };
        assert_eq!(*inner, HirType::I32);
    }

    // Regression: non-async lambdas must carry a real
    // `Function(sig)` type, not `Unit`.
    #[test]
    fn non_async_lambda_has_function_type() {
        let mut ctx = LowerCtx::new();
        let body_expr = Expression::new(ExpressionKind::IntLiteral(0), sp(), NodeId::new(0));
        let body = LambdaBody::Expression(Box::new(body_expr));
        let params = vec![LambdaParam {
            name: "x".into(),
            param_type: Some(AxleType::I32),
        }];
        let e = check(&mut ctx, &params, &body, false, sp());
        let HirType::Function(sig) = e.ty else {
            panic!("expected Function sig, got {:?}", e.ty);
        };
        assert_eq!(sig.params, vec![HirType::I32]);
        assert_eq!(*sig.return_type, HirType::I32);
        assert!(!sig.is_async);
    }

    #[test]
    fn lambda_params_scoped_to_body_only() {
        let mut ctx = LowerCtx::new();
        let body = LambdaBody::Expression(Box::new(Expression::new(
            ExpressionKind::IntLiteral(0),
            sp(),
            NodeId::new(0),
        )));
        let params = vec![LambdaParam {
            name: "p".into(),
            param_type: Some(AxleType::I32),
        }];
        let _ = check(&mut ctx, &params, &body, false, sp());
        assert!(ctx.fn_ctx.scope.lookup("p").is_none());
    }
}
