//! `(params) => body` and `async (params) => body`.
//!
//! The body is lowered with the same machinery as a regular function — a
//! fresh scope frame for the parameters, then the body walk. What happens
//! next depends on the lambda:
//!
//! * **capturing** (reads an enclosing local / param / `self`) → rejected
//!   with E0700 (non-capturing-only lowering);
//! * **untyped params with no inferable type** → rejected (annotate, or use
//!   the lambda where its function type is known);
//! * **non-async, non-capturing** → *hoisted* into a fresh top-level
//!   `HirFunction` and the expression becomes `HirExprKind::FnValue(fid)`, a
//!   first-class function value, so the body flows through every function
//!   pass (drop / escape / slot-class / may-throw) like a named function;
//! * **async** → kept as a `HirLambda` on `HirProgram.lambdas` +
//!   `HirExprKind::Lambda(id)` (async lowering is still gated by E0700).

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::scope::{Symbol, SymbolKind};
use crate::hir_builder::stmt::block;
use crate::hir_builder::types::resolve_type;
use axle_ast::expression::{LambdaBody, LambdaParam};
use axle_diagnostics::Span;
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, HirVisit};
use axle_hir::{
    FunctionSig, HirBlock, HirExpr, HirExprKind, HirLValue, HirLambda, HirParameter, HirType,
    LambdaId,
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
    // The expected function signature (set by the call / `let` site that is
    // about to receive this lambda) types any untyped parameter.
    let expected = ctx.fn_ctx.expected_lambda_sig.take();
    // Snapshot the param / local id high-water marks before lowering the
    // lambda. Every id the lambda mints for its own params and body-locals is
    // ≥ these marks; a referenced `Param` / `Local` *below* a mark therefore
    // belongs to an enclosing scope — a capture (§ non-capturing-only).
    let param_lo = ctx.fn_ctx.next_param_id.high_water();
    let local_lo = ctx.fn_ctx.next_local_id.high_water();
    // The expected return type (from the context's function-type slot) pins the
    // lambda's own return type: it types a block body that yields via `return`
    // rather than a trailing expression, and lets the body's `return e` be
    // checked against it.
    let expected_return = expected.as_ref().map(|s| (*s.return_type).clone());
    let (hir_params, hir_body, body_return) = ctx.with_scope(|ctx| {
        let hir_params = lower_params(ctx, params, expected.as_ref(), span);
        ctx.fn_ctx.current_return_type = expected_return.clone();
        let (hir_body, body_return) = lower_body(ctx, body);
        (hir_params, hir_body, body_return)
    });
    ctx.fn_ctx.current_return_type = prev_return;
    let return_type = resolve_lambda_return_type(&hir_body, body_return, expected_return);

    // An untyped parameter with no inferable type stays `Error`: reject with a
    // pointed diagnostic (annotate, or use the lambda where its function type
    // is known) rather than hoisting an `Error`-typed function.
    if hir_params.iter().any(|p| matches!(p.ty, HirType::Error)) {
        ctx.err(crate::error::SemanticError::lambda_param_type_unresolved(
            span,
        ));
        return ctx.make_error(span, HirType::Unit);
    }

    // Non-capturing lambdas only: a lambda that reads or writes an enclosing
    // local / parameter (or `self`) is rejected with E0700 + a hint. The
    // hoist pass turns every surviving (non-capturing) lambda into a top-level
    // function, which has no environment to carry captures.
    if captures_outer(&hir_body, param_lo, local_lo) {
        ctx.err(crate::error::SemanticError::lambda_not_implemented(span));
        return ctx.make_error(span, HirType::Unit);
    }

    // Async lambdas are not lowered yet: keep the `HirLambda` on
    // `HirProgram.lambdas` so `unsupported_features` rejects it with E0700.
    // (Async needs the same closure capture the non-capturing path defers.)
    if is_async {
        let lambda = HirLambda {
            id: LambdaId::new(0),
            params: hir_params,
            return_type: return_type.clone(),
            body: hir_body,
            is_async,
            span,
        };
        let id = ctx.program.push_lambda(lambda);
        return ctx.make_expr(
            span,
            HirType::Future(Box::new(return_type)),
            HirExprKind::Lambda(id),
        );
    }

    // Non-async, non-capturing lambda: hoist the body into a fresh top-level
    // `HirFunction` and yield a first-class function value (`FnValue`). The
    // hoisted function then flows through every function pass (drop/escape/
    // slot-class/may_throw) exactly like a named one — a lambda body left on
    // `HirProgram.lambdas` would be skipped by those passes (they iterate
    // `program.functions`). Pushing a function during body lowering appends a
    // fresh slot; the enclosing function updates its own reserved slot, so
    // there is no collision (mirrors ordinary nested-fn pushes).
    let param_types: Vec<HirType> = hir_params.iter().map(|p| p.ty.clone()).collect();
    let sig = FunctionSig {
        params: param_types,
        return_type: Box::new(return_type.clone()),
        is_async: false,
        is_variadic: false,
    };
    let fid = hoist_to_function(ctx, hir_params, return_type, hir_body, local_lo, span);
    ctx.make_expr(span, HirType::Function(sig), HirExprKind::FnValue(fid))
}

/// The lambda's own return type: adopt the expected return type only when the
/// body yields NO value of its own — a block with no trailing result (it
/// returns via `return`, or is empty), or an uninferable body (`Error`). A body
/// with a trailing result — an expression body, or a block ending in an
/// expression — keeps that result's type, even when it is `Unit` (a void call),
/// so a mismatch against the expected slot surfaces as a normal `E0001` at the
/// call / `let` site rather than an invalid-IR codegen failure. Keying on
/// `result.is_none()` (not `body_return == Unit`) is what distinguishes a
/// `return`-terminated block from an expression body that evaluates to `Unit`.
fn resolve_lambda_return_type(
    hir_body: &HirBlock,
    body_return: HirType,
    expected_return: Option<HirType>,
) -> HirType {
    let adopt_expected = hir_body.result.is_none() || matches!(body_return, HirType::Error);
    match expected_return {
        Some(exp) if adopt_expected => exp,
        _ => body_return,
    }
}

/// Move a non-capturing lambda's params, return type, body, and the locals it
/// declared into a fresh top-level `HirFunction`, returning its `FunctionId`.
/// The lambda's body-locals (id ≥ `local_lo`) are drained off the enclosing
/// function's `current_locals` so they land on the hoisted function, not its
/// parent.
fn hoist_to_function(
    ctx: &mut LowerCtx,
    params: Vec<HirParameter>,
    return_type: HirType,
    body: HirBlock,
    local_lo: u32,
    span: Span,
) -> axle_hir::FunctionId {
    let mut owned_locals = Vec::new();
    let mut kept = Vec::with_capacity(ctx.fn_ctx.current_locals.len());
    for l in std::mem::take(&mut ctx.fn_ctx.current_locals) {
        if l.id.0 >= local_lo {
            owned_locals.push(l);
        } else {
            kept.push(l);
        }
    }
    ctx.fn_ctx.current_locals = kept;

    let name = format!(
        "{}lambda_{}",
        axle_hir::naming::INTERNAL_PREFIX,
        ctx.program.functions.len()
    );
    let hf = axle_hir::HirFunction {
        kind: axle_hir::HirFunctionKind::Free,
        name,
        params,
        return_type,
        body,
        locals: owned_locals,
        next_local_id: ctx.fn_ctx.next_local_id.high_water(),
        span,
        // Every hoisted lambda is a function *value* target, so it takes
        // the env-leading calling convention (LLVM param 0 = opaque
        // `ptr env`) even though a non-capturing lambda reads nothing
        // from it. This is what lets a bare fn, a hoisted lambda, and a
        // future capturing closure share one `(params) => ret` slot
        // representation. Empty layout — Stage 0 captures nothing.
        closure_env: Some(axle_hir::ClosureEnvLayout::default()),
        ..Default::default()
    };
    ctx.program.push_function(hf)
}

/// `true` when the lambda body reads or writes a binding that belongs to an
/// enclosing scope — an outer local / parameter (id below the pre-lambda
/// high-water mark) or `self`. Such a lambda would need a closure
/// environment, which the non-capturing-only lowering does not build.
fn captures_outer(body: &HirBlock, param_lo: u32, local_lo: u32) -> bool {
    let mut scan = CaptureScan {
        param_lo,
        local_lo,
        captured: false,
    };
    scan.visit_block(body);
    scan.captured
}

/// Walks a lambda body flagging any reference to a binding minted before the
/// lambda (an enclosing local / param) or to `self`. A nested lambda's body
/// lives out-of-line on `HirProgram.lambdas`, so [`walk_hir_expr`] treats it
/// as a leaf and this scan does not descend into it — each lambda is checked
/// against its own scope when it is built.
struct CaptureScan {
    param_lo: u32,
    local_lo: u32,
    captured: bool,
}

impl HirVisit for CaptureScan {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Param(id) if id.0 < self.param_lo => self.captured = true,
            HirExprKind::Local(id) if id.0 < self.local_lo => self.captured = true,
            HirExprKind::SelfExpr => self.captured = true,
            _ => {}
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Param(id) if id.0 < self.param_lo => self.captured = true,
            HirLValue::Local(id) if id.0 < self.local_lo => self.captured = true,
            _ => {}
        }
        walk_hir_lvalue(self, lvalue);
    }
}

fn lower_params(
    ctx: &mut LowerCtx,
    params: &[LambdaParam],
    expected: Option<&FunctionSig>,
    span: Span,
) -> Vec<HirParameter> {
    params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            // A typed parameter resolves its annotation; an untyped one
            // (`(a, b) => …`) adopts the expected function type's `i`-th
            // parameter when the context provides one (a call arg against a
            // `(T, T) => …` slot, or a `let f : (…) => … = …`). With no
            // expected type an untyped parameter poisons to `Error` — the
            // lambda is then rejected (E0001 on its body) rather than
            // silently typed `Unit`.
            let ty = match &p.param_type {
                Some(t) => resolve_type(ctx, t, span),
                None => expected
                    .and_then(|sig| sig.params.get(i))
                    .cloned()
                    .unwrap_or(HirType::Error),
            };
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
        // A non-async lambda is hoisted to a top-level function; the value is
        // a `FnValue` referencing it.
        let HirExprKind::FnValue(fid) = e.kind else {
            panic!("expected FnValue, got {:?}", e.kind);
        };
        // The hoisted function's body must carry a `result` expression
        // (invariant I11).
        let f = &ctx.program.functions[fid.0 as usize];
        assert!(f.body.result.is_some());
        assert_eq!(f.params.len(), 1);
    }

    #[test]
    fn block_body_lambda_has_no_result() {
        let mut ctx = LowerCtx::new();
        let body = LambdaBody::Block(AstBlock::empty(sp()));
        let e = check(&mut ctx, &[], &body, false, sp());
        let HirExprKind::FnValue(fid) = e.kind else {
            panic!("expected FnValue, got {:?}", e.kind);
        };
        let f = &ctx.program.functions[fid.0 as usize];
        assert!(f.body.result.is_none());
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
    fn capturing_lambda_is_rejected() {
        // A lambda that reads an enclosing local captures it — rejected
        // (non-capturing-only), yielding an `Error` node rather than a value.
        let mut ctx = LowerCtx::new();
        let outer = ctx.alloc_local_id();
        ctx.fn_ctx.scope.declare(
            "outer".into(),
            Symbol {
                kind: SymbolKind::Local(outer),
                ty: HirType::I32,
                mutability: axle_ast::Mutability::Mutable,
            },
        );
        let body = LambdaBody::Expression(Box::new(Expression::new(
            ExpressionKind::Identifier("outer".into()),
            sp(),
            NodeId::new(0),
        )));
        let e = check(&mut ctx, &[], &body, false, sp());
        assert!(
            matches!(e.kind, HirExprKind::Error),
            "a capturing lambda must be rejected, got {:?}",
            e.kind
        );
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
