//! `(params) => body` and `async (params) => body`.
//!
//! The body is lowered with the same machinery as a regular function — a
//! fresh scope frame for the parameters, then the body walk. What happens
//! next depends on the lambda:
//!
//! * **untyped params with no inferable type** → rejected (annotate, or use
//!   the lambda where its function type is known);
//! * **async** → kept as a `HirLambda` on `HirProgram.lambdas` +
//!   `HirExprKind::Lambda(id)` (async lowering is still gated by E0700);
//! * **non-async, non-capturing** → *hoisted* into a fresh top-level
//!   `HirFunction` and the expression becomes `HirExprKind::FnValue(fid)`, a
//!   first-class function value, so the body flows through every function
//!   pass (drop / escape / slot-class / may-throw) like a named function;
//! * **non-async, capturing by-value scalars** → the outer bindings the body
//!   reads are collected into an ordered capture set; the body is rewritten
//!   so each such read becomes an [`HirExprKind::EnvCapture`], the hoisted
//!   function carries the capture layout on its `closure_env`, and the
//!   expression becomes [`HirExprKind::Closure`] carrying the capture set
//!   (each read in *this* — the creating — frame). Escape analysis then
//!   picks a stack or heap environment tier.
//!
//! Captures are by-value scalars or a `Shared<T>` handle (co-owned into
//! the environment). Capturing an owning / non-scalar value (E0731),
//! `self` or a nested capturing closure (E0700), writing to a captured
//! binding (E0733), or letting a capturing closure cross `spawn` / `await`
//! (E0734) are each rejected with a pointed diagnostic.

use std::collections::HashMap;
use std::mem;

use axle_ast::expression::{LambdaBody, LambdaParam};
use axle_diagnostics::Span;
use axle_hir::{
    naming, Capture, CaptureMode, CaptureSource, ClosureEnvLayout, EnvTier, FnAbi, FunctionId,
    FunctionSig, HirBlock, HirClosure, HirExpr, HirExprKind, HirFunctionKind, HirLambda,
    HirParameter, HirType, LambdaId,
};

use super::lambda_capture::{reject_capture, rewrite_body_captures, scan_captures};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::function::lower_param::bind_param;
use crate::hir_builder::stmt::block;
use crate::hir_builder::types::resolve_type;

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
    // Whether this lambda is being lowered *inside* another lambda's body — a
    // nested capturing closure, rejected in Stage 1 (E0700). Read before the
    // depth is bumped for this lambda's own body walk.
    let is_nested = ctx.fn_ctx.lambda_depth > 0;
    // Snapshot the param / local id high-water marks before lowering the
    // lambda. Every id the lambda mints for its own params and body-locals is
    // ≥ these marks; a referenced `Param` / `Local` *below* a mark therefore
    // belongs to an enclosing scope — a capture.
    let param_lo = ctx.fn_ctx.next_param_id.high_water();
    let local_lo = ctx.fn_ctx.next_local_id.high_water();
    // The expected return type (from the context's function-type slot) pins the
    // lambda's own return type: it types a block body that yields via `return`
    // rather than a trailing expression, and lets the body's `return e` be
    // checked against it.
    let expected_return = expected.as_ref().map(|s| (*s.return_type).clone());
    // Bump the nesting depth while this body walks so any lambda lowered
    // inside it sees `is_nested == true`.
    ctx.fn_ctx.lambda_depth += 1;
    let (hir_params, mut hir_body, body_return) = ctx.with_scope(|ctx| {
        let hir_params = lower_params(ctx, params, expected.as_ref(), span);
        ctx.fn_ctx.current_return_type = expected_return.clone();
        let (hir_body, body_return) = lower_body(ctx, body);
        (hir_params, hir_body, body_return)
    });
    ctx.fn_ctx.lambda_depth -= 1;
    ctx.fn_ctx.current_return_type = prev_return;
    let return_type = resolve_lambda_return_type(&hir_body, body_return, expected_return);

    // An untyped parameter with no inferable type stays `Error`: reject with a
    // pointed diagnostic (annotate, or use the lambda where its function type
    // is known) rather than hoisting an `Error`-typed function.
    if hir_params.iter().any(|p| matches!(p.ty, HirType::Error)) {
        ctx.err(SemanticError::lambda_param_type_unresolved(span));
        return ctx.make_error(span, HirType::Unit);
    }

    // The ordered, de-duplicated set of enclosing bindings the body reads
    // (first-seen order = environment field order), plus whether it reads
    // `self` or writes a captured binding.
    let scan = scan_captures(&hir_body, param_lo, local_lo);

    // Async lambdas are not lowered yet: keep the `HirLambda` on
    // `HirProgram.lambdas` so `unsupported_features` rejects it with E0701.
    // (Async capture needs a coroutine-frame environment, still queued.)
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

    let sig = FunctionSig {
        params: hir_params.iter().map(|p| p.ty.clone()).collect(),
        return_type: Box::new(return_type.clone()),
        is_async: false,
        is_variadic: false,
        abi: FnAbi::Axle,
    };

    // Non-async, non-capturing lambda: hoist the body into a fresh top-level
    // `HirFunction` and yield a first-class function value (`FnValue`). The
    // hoisted function then flows through every function pass (drop/escape/
    // slot-class/may_throw) exactly like a named one — a lambda body left on
    // `HirProgram.lambdas` would be skipped by those passes (they iterate
    // `program.functions`). Pushing a function during body lowering appends a
    // fresh slot; the enclosing function updates its own reserved slot, so
    // there is no collision (mirrors ordinary nested-fn pushes).
    // A lambda touches its enclosing scope when it reads an outer binding,
    // reads `self`, or writes an outer binding. Only a lambda with none of
    // these is truly non-capturing and hoists to a bare `FnValue`.
    let is_capturing = !scan.captures.is_empty() || scan.captures_self || scan.writes_capture;
    if !is_capturing {
        let fid = hoist_to_function(
            ctx,
            hir_params,
            return_type,
            hir_body,
            local_lo,
            ClosureEnvLayout::default(),
            span,
        );
        return ctx.make_expr(span, HirType::Function(sig), HirExprKind::FnValue(fid));
    }

    // Capturing lambda: enforce the Stage-1 restrictions (by-value scalars
    // only, no `self`, no nested capture, no writes to captures).
    if let Some(err) = reject_capture(ctx, &scan, is_nested, span) {
        return err;
    }

    // Build the capture set + environment layout, rewrite each captured read
    // in the body into an `EnvCapture(i)`, hoist the rewritten body carrying
    // the layout, and yield a `Closure`. The environment tier defaults to
    // `Heap` (always safe); escape analysis downgrades a non-escaping one to
    // `Stack`.
    let captures: Vec<Capture> = scan
        .captures
        .iter()
        .map(|c| Capture {
            source: c.source,
            ty: c.ty.clone(),
            mode: CaptureMode::ByValueCopy,
            refcount_on_capture: false,
            // Stamped later by `hir_passes::local_nullability`.
            nullability: Default::default(),
        })
        .collect();
    let layout = ClosureEnvLayout {
        field_tys: captures.iter().map(|c| c.ty.clone()).collect(),
    };
    let index_of: HashMap<CaptureSource, u32> = scan
        .captures
        .iter()
        .enumerate()
        .map(|(i, c)| (c.source, i as u32))
        .collect();
    rewrite_body_captures(&mut hir_body, &index_of, param_lo, local_lo);
    let fid = hoist_to_function(
        ctx,
        hir_params,
        return_type,
        hir_body,
        local_lo,
        layout,
        span,
    );
    ctx.make_expr(
        span,
        HirType::Function(sig),
        HirExprKind::Closure(HirClosure {
            escape: Default::default(),
            fid,
            captures,
            env_tier: EnvTier::Heap,
        }),
    )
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

/// Move a lambda's params, return type, body, and the locals it declared
/// into a fresh top-level `HirFunction`, returning its `FunctionId`. The
/// lambda's body-locals (id ≥ `local_lo`) are drained off the enclosing
/// function's `current_locals` so they land on the hoisted function, not
/// its parent. `env_layout` is the closure environment layout stamped on
/// `closure_env` — empty for a non-capturing lambda, the captured field
/// types for a capturing one.
fn hoist_to_function(
    ctx: &mut LowerCtx,
    params: Vec<HirParameter>,
    return_type: HirType,
    body: HirBlock,
    local_lo: u32,
    env_layout: ClosureEnvLayout,
    span: Span,
) -> FunctionId {
    let mut owned_locals = Vec::new();
    let mut kept = Vec::with_capacity(ctx.fn_ctx.current_locals.len());
    for l in mem::take(&mut ctx.fn_ctx.current_locals) {
        if l.id.0 >= local_lo {
            owned_locals.push(l);
        } else {
            kept.push(l);
        }
    }
    ctx.fn_ctx.current_locals = kept;

    let name = format!(
        "{}lambda_{}",
        naming::INTERNAL_PREFIX,
        ctx.program.functions.len()
    );
    let hf = axle_hir::HirFunction {
        kind: HirFunctionKind::Free,
        name,
        params,
        return_type,
        body,
        locals: owned_locals,
        next_local_id: ctx.fn_ctx.next_local_id.high_water(),
        span,
        // Every hoisted lambda is a function *value* target, so it takes
        // the closure calling convention (the opaque `ptr env` is the
        // trailing LLVM parameter). This is what lets a bare fn, a hoisted
        // non-capturing lambda, and a capturing closure share one
        // `(params) => ret` slot representation. The layout is empty for a
        // non-capturing lambda (env is null and never read) and carries the
        // captured field types for a capturing one — codegen reads field `i`
        // for each `EnvCapture(i)`.
        closure_env: Some(env_layout),
        ..Default::default()
    };
    ctx.program.push_function(hf)
}

/// Lower a lambda's parameter list and bind each name through the same
/// [`bind_param`] a function signature uses; only the typing differs.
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
            bind_param(ctx, &p.name, id, &ty, span);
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
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::statement::Block as AstBlock;
    use axle_ast::types::AxleType;
    use axle_ast::Mutability;
    use axle_common::NodeId;

    use super::*;
    use crate::error::ErrorCode;
    use crate::hir_builder::scope::{Symbol, SymbolKind};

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

    /// Declare an outer binding named `outer` of type `ty` and lower a
    /// lambda whose body reads it — the capturing case.
    fn check_capturing(ty: HirType) -> (LowerCtx, HirExpr) {
        let mut ctx = LowerCtx::new();
        let outer = ctx.alloc_local_id();
        ctx.fn_ctx.scope.declare(
            "outer".into(),
            Symbol {
                kind: SymbolKind::Local(outer),
                ty,
                mutability: Mutability::Mutable,
            },
        );
        let body = LambdaBody::Expression(Box::new(Expression::new(
            ExpressionKind::Identifier("outer".into()),
            sp(),
            NodeId::new(0),
        )));
        let e = check(&mut ctx, &[], &body, false, sp());
        (ctx, e)
    }

    #[test]
    fn capturing_scalar_lambda_yields_closure() {
        // A lambda reading an enclosing *scalar* local captures it by value:
        // the value is a `Closure` carrying the single capture, and the
        // hoisted body no longer reads the outer local (it reads its env).
        let (ctx, e) = check_capturing(HirType::I32);
        let HirExprKind::Closure(c) = &e.kind else {
            panic!("expected a Closure, got {:?}", e.kind);
        };
        assert_eq!(c.captures.len(), 1, "one captured binding");
        assert!(matches!(c.captures[0].source, CaptureSource::Local(_)));
        assert_eq!(c.captures[0].ty, HirType::I32);
        // The hoisted body's read is rewritten to an env load, and the
        // hoisted function carries the capture layout.
        let f = &ctx.program.functions[c.fid.0 as usize];
        assert_eq!(
            f.closure_env.as_ref().map(|l| l.field_tys.len()),
            Some(1),
            "the hoisted function carries a one-field env layout"
        );
    }

    #[test]
    fn capturing_owning_value_is_rejected() {
        // Capturing a non-scalar (`string`) by value is not yet supported
        // (E0731) — yields an `Error` node rather than a value.
        let (_ctx, e) = check_capturing(HirType::String);
        assert!(
            matches!(e.kind, HirExprKind::Error),
            "capturing an owning value must be rejected, got {:?}",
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

    #[test]
    fn test_lambda_duplicate_param_name_reports_e0003() {
        let mut ctx = LowerCtx::new();
        let body = LambdaBody::Expression(Box::new(Expression::new(
            ExpressionKind::IntLiteral(0),
            sp(),
            NodeId::new(0),
        )));
        let params = vec![
            LambdaParam {
                name: "x".into(),
                param_type: Some(AxleType::I32),
            },
            LambdaParam {
                name: "x".into(),
                param_type: Some(AxleType::I32),
            },
        ];
        let _ = check(&mut ctx, &params, &body, false, sp());
        let errs = ctx.take_errors();
        assert!(
            errs.iter().any(|e| e.code == ErrorCode::E0003),
            "expected E0003 for a real duplicate lambda parameter name, got {errs:?}"
        );
    }

    #[test]
    fn test_lambda_repeated_discard_param_is_not_a_duplicate() {
        let mut ctx = LowerCtx::new();
        let body = LambdaBody::Expression(Box::new(Expression::new(
            ExpressionKind::IntLiteral(0),
            sp(),
            NodeId::new(0),
        )));
        let params = vec![
            LambdaParam {
                name: "_".into(),
                param_type: Some(AxleType::I32),
            },
            LambdaParam {
                name: "_".into(),
                param_type: Some(AxleType::I32),
            },
        ];
        let _ = check(&mut ctx, &params, &body, false, sp());
        assert!(
            ctx.take_errors().is_empty(),
            "two `_` lambda parameters are not a name collision"
        );
    }
}
