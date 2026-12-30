//! `(params) => body`.
//!
//! The body is lowered with the same machinery as a regular function — a
//! fresh scope frame for the parameters, then the body walk. What happens
//! next depends on the lambda:
//!
//! * **untyped params with no inferable type** → rejected (annotate, or use
//!   the lambda where its function type is known);
//! * **non-capturing** → *hoisted* into a fresh top-level
//!   `HirFunction` and the expression becomes `HirExprKind::FnValue(fid)`, a
//!   first-class function value, so the body flows through every function
//!   pass (drop / escape / slot-class / may-throw) like a named function;
//! * **capturing by-value scalars** → the outer bindings the body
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

use axle_common::abi::stdlib_naming;
use axle_diagnostics::Span;
use axle_hir_core::ids::FunctionId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::{FnAbi, FunctionSig, HirType};
use axle_hir_core::verdict::HirFunctionKind;

use axle_ast::declaration::OwnershipKind;
use axle_ast::expression::{LambdaBody, LambdaParam};
use axle_hir::expr::{
    Capture, CaptureMode, CaptureSource, ClosureEnvLayout, EnvTier, HirClosure, HirExpr,
    HirExprKind,
};
use axle_hir::program::HirParameter;
use axle_hir::stmt::HirBlock;

use super::lambda_capture::{
    reject_capture, rewrite_body_captures, scan_captures, LambdaNesting, OuterBindings,
};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::function::lower_param::bind_param;
use crate::hir_builder::stmt::block;
use crate::hir_builder::types::resolve_slot_type;

pub(crate) fn check(
    ctx: &mut LowerCtx,
    params: &[LambdaParam],
    body: &LambdaBody,
    span: Span,
) -> HirExpr {
    // A lambda has its own (inferred) return type, so the enclosing function's
    // pinned return type must not leak into its body — else a `return <primitive>;`
    // inside would box against the outer trait return slot (primitive→trait
    // coercion). Cleared for the body walk and restored after.
    let prev_return = ctx.fn_ctx.current_return_type.take();
    // The expected function signature (set by the call / `let` site that is
    // about to receive this lambda) types any untyped parameter.
    let expected = ctx.fn_ctx.expected_lambda_sig.take();
    // Whether this lambda is being lowered *inside* another lambda's body — a
    // nested capturing closure, rejected in Stage 1 (E0700). Read before the
    // depth is bumped for this lambda's own body walk.
    let nesting = if ctx.fn_ctx.lambda_depth > 0 {
        LambdaNesting::Nested
    } else {
        LambdaNesting::Outermost
    };
    let outer = OuterBindings::before_lambda(&ctx.fn_ctx);
    // The expected return type (from the context's function-type slot) pins the
    // lambda's own return type: it types a block body that yields via `return`
    // rather than a trailing expression, and lets the body's `return e` be
    // checked against it.
    let expected_return = expected.as_ref().map(|s| (*s.return_type).clone());
    // Bump the nesting depth while this body walks so any lambda lowered
    // inside it sees `Nested`.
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

    // No `Error`-typed function is hoisted. A written type that failed was reported
    // where it was resolved; an untyped parameter nothing types is reported here.
    if hir_params.iter().any(|p| matches!(p.ty, HirType::Error)) {
        let is_untyped = |(written, lowered): (&LambdaParam, &HirParameter)| {
            written.param_type.is_none() && matches!(lowered.ty, HirType::Error)
        };
        if params.iter().zip(&hir_params).any(is_untyped) {
            ctx.err(SemanticError::lambda_param_type_unresolved(span));
        }
        return ctx.make_error(span, HirType::Error);
    }

    // The ordered, de-duplicated set of enclosing bindings the body reads
    // (first-seen order = environment field order), plus whether it reads
    // `self` or writes a captured binding.
    let scan = scan_captures(&hir_body, outer);

    let sig = FunctionSig {
        params: hir_params.iter().map(|p| p.ty.clone()).collect(),
        return_type: Box::new(return_type.clone()),
        is_variadic: false,
        abi: FnAbi::Axle,
    };

    // Non-capturing lambda: hoist the body into a fresh top-level
    // `HirFunction` so it flows through every function pass (drop / escape /
    // slot-class / may_throw) like a named one. A lambda captures when it reads an
    // outer binding, reads `self`, or writes an outer one.
    let is_capturing = !scan.captures.is_empty() || scan.captures_self || scan.writes_capture;
    if !is_capturing {
        let fid = LambdaFunction {
            params: hir_params,
            return_type,
            body: hir_body,
            outer,
            env_layout: ClosureEnvLayout::default(),
            span,
        }
        .hoist(ctx);
        return ctx.make_expr(span, HirType::Function(sig), HirExprKind::FnValue(fid));
    }

    // Capturing lambda: enforce the Stage-1 restrictions (by-value scalars
    // only, no `self`, no nested capture, no writes to captures).
    if let Some(err) = reject_capture(ctx, &scan, nesting, span) {
        return err;
    }

    // Build the capture set + environment layout, rewrite each captured read in
    // the body into an `EnvCapture(i)`, hoist the rewritten body carrying the
    // layout, and yield a `Closure`. The environment tier defaults to `Heap`
    // (always safe); escape analysis downgrades a non-escaping one to `Stack`.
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
    let index_of: HashMap<CaptureSource, FieldIndex> = FieldIndex::numbered(&scan.captures)
        .map(|(index, capture)| (capture.source, index))
        .collect();
    rewrite_body_captures(&mut hir_body, &index_of, outer);
    let fid = LambdaFunction {
        params: hir_params,
        return_type,
        body: hir_body,
        outer,
        env_layout: layout,
        span,
    }
    .hoist(ctx);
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

/// What a lambda becomes once its body is lowered: the pieces of the top-level
/// function it is hoisted into.
struct LambdaFunction {
    params: Vec<HirParameter>,
    return_type: HirType,
    body: HirBlock,
    outer: OuterBindings,
    /// The closure environment layout stamped on `closure_env`: empty for a
    /// non-capturing lambda, the captured field types for a capturing one.
    env_layout: ClosureEnvLayout,
    span: Span,
}

impl LambdaFunction {
    /// Push the function and return its id. The locals the lambda declared are
    /// drained off the enclosing function's `current_locals` so they land on
    /// the hoisted function, not its parent.
    fn hoist(self, ctx: &mut LowerCtx) -> FunctionId {
        let (owned_locals, kept): (Vec<_>, Vec<_>) = mem::take(&mut ctx.fn_ctx.current_locals)
            .into_iter()
            .partition(|local| self.outer.owns_local(local.id));
        ctx.fn_ctx.current_locals = kept;

        let name = format!(
            "{}lambda_{}",
            stdlib_naming::INTERNAL_PREFIX,
            ctx.program.functions.len()
        );
        let function = axle_hir::program::HirFunction {
            kind: HirFunctionKind::Free,
            name,
            params: self.params,
            return_type: self.return_type,
            body: self.body,
            locals: owned_locals,
            next_local_id: ctx.fn_ctx.next_local_id.high_water(),
            span: self.span,
            // A function *value* target takes the closure calling convention
            // (the opaque `ptr env` is the trailing LLVM parameter), so a bare
            // fn, a hoisted non-capturing lambda and a capturing closure share
            // one `(params) => ret` representation.
            closure_env: Some(self.env_layout),
            ..Default::default()
        };
        ctx.program.push_function(function)
    }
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
            // A typed parameter resolves its annotation; an untyped one adopts
            // the expected function type's `i`-th parameter. With no expected
            // type it poisons to `Error` (the lambda is rejected, E0001) rather
            // than being silently typed `Unit`.
            let ty = match &p.param_type {
                Some(t) => resolve_slot_type(ctx, t, span),
                None => expected
                    .and_then(|sig| sig.params.get(i))
                    .cloned()
                    .unwrap_or(HirType::Error),
            };
            let id = ctx.alloc_param_id();
            let ownership = OwnershipKind::Borrowed;
            bind_param(ctx, &p.name, id, &ty, ownership, span);
            HirParameter::new(id, p.name.clone(), ty, ownership, span)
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
    use axle_common::NodeId;

    use axle_ast::declaration::Mutability;
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::statement::Block as AstBlock;
    use axle_ast::types::AxleType;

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
        let e = check(&mut ctx, &params, &body, sp());
        // A non-capturing lambda is hoisted to a top-level function; the value is
        // a `FnValue` referencing it.
        let HirExprKind::FnValue(fid) = e.kind else {
            panic!("expected FnValue, got {:?}", e.kind);
        };
        // The hoisted function's body must carry a `result` expression
        // (invariant I11).
        let f = ctx.program.function(fid);
        assert!(f.body.result.is_some());
        assert_eq!(f.params.len(), 1);
    }

    #[test]
    fn block_body_lambda_has_no_result() {
        let mut ctx = LowerCtx::new();
        let body = LambdaBody::Block(AstBlock::empty(sp()));
        let e = check(&mut ctx, &[], &body, sp());
        let HirExprKind::FnValue(fid) = e.kind else {
            panic!("expected FnValue, got {:?}", e.kind);
        };
        let f = ctx.program.function(fid);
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
        let e = check(&mut ctx, &[], &body, sp());
        let HirType::Function(sig) = e.ty else {
            panic!("expected Function sig, got {:?}", e.ty);
        };
        assert_eq!(
            *sig.return_type,
            HirType::I32,
            "block-bodied lambda must adopt its trailing-result type"
        );
    }

    // Regression: lambdas must carry a real
    // `Function(sig)` type, not `Unit`.
    #[test]
    fn lambda_has_function_type() {
        let mut ctx = LowerCtx::new();
        let body_expr = Expression::new(ExpressionKind::IntLiteral(0), sp(), NodeId::new(0));
        let body = LambdaBody::Expression(Box::new(body_expr));
        let params = vec![LambdaParam {
            name: "x".into(),
            param_type: Some(AxleType::I32),
        }];
        let e = check(&mut ctx, &params, &body, sp());
        let HirType::Function(sig) = e.ty else {
            panic!("expected Function sig, got {:?}", e.ty);
        };
        assert_eq!(sig.params, vec![HirType::I32]);
        assert_eq!(*sig.return_type, HirType::I32);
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
        let e = check(&mut ctx, &[], &body, sp());
        (ctx, e)
    }

    #[test]
    fn capturing_scalar_lambda_yields_closure() {
        // A lambda reading an enclosing *scalar* local captures it by value:
        // the value is a `Closure` carrying the single capture, and the
        // hoisted body reads its env, not the outer local.
        let (ctx, e) = check_capturing(HirType::I32);
        let HirExprKind::Closure(c) = &e.kind else {
            panic!("expected a Closure, got {:?}", e.kind);
        };
        assert_eq!(c.captures.len(), 1, "one captured binding");
        assert!(matches!(c.captures[0].source, CaptureSource::Local(_)));
        assert_eq!(c.captures[0].ty, HirType::I32);
        // The hoisted body's read is rewritten to an env load, and the
        // hoisted function carries the capture layout.
        let f = ctx.program.function(c.fid);
        assert_eq!(
            f.closure_env.as_ref().map(|l| l.field_tys.len()),
            Some(1),
            "the hoisted function carries a one-field env layout"
        );
    }

    #[test]
    fn capturing_owning_value_is_rejected() {
        // Capturing a non-scalar (`string`) by value is refused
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
        let _ = check(&mut ctx, &params, &body, sp());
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
        let _ = check(&mut ctx, &params, &body, sp());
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
        let _ = check(&mut ctx, &params, &body, sp());
        assert!(
            ctx.take_errors().is_empty(),
            "two `_` lambda parameters are not a name collision"
        );
    }
}
