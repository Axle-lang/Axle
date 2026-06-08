//! String concatenation — `"a" + "b"` and `f"hello ${name}"`.
//!
//! Both shapes lower to the first-class `StringConcat` HIR variant
//! so codegen can emit a single runtime call rather than walking a
//! left-leaning `Binary(Add)` chain.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::leaves::literals;
use axle_ast::expression::StringPart;
use axle_diagnostics::Span;
use axle_hir::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirType};

/// Build a `StringConcat` from a `Binary(Add, _, _)` whose left or
/// right operand is of `HirType::String`. Non-string operands are
/// auto-coerced to `string` via the appropriate stdlib stringify
/// helper (`i32ToString`, `i64ToString`, `f64ToString`,
/// `boolToString`) — matches standard implicit-concat rules.
/// Operands whose type has no stringify path surface a typed E0001
/// pointing at `std/text` for the right helper.
pub(crate) fn concat_two(ctx: &mut LowerCtx, lhs: HirExpr, rhs: HirExpr, span: Span) -> HirExpr {
    let lhs = ensure_string(ctx, lhs);
    let rhs = ensure_string(ctx, rhs);
    ctx.make_expr(
        span,
        HirType::String,
        HirExprKind::StringConcat {
            parts: vec![lhs, rhs],
        },
    )
}

/// Coerce `expr` to `HirType::String`. No-op when it already is; for
/// numeric / boolean types, wraps the expression in a `HirCall`
/// targeting the matching `*ToString` stdlib free function (which is
/// synthesised on first use). Non-coercible operands emit an error
/// and pass through as `HirType::Error` so subsequent passes don't
/// cascade.
fn ensure_string(ctx: &mut LowerCtx, expr: HirExpr) -> HirExpr {
    if matches!(expr.ty, HirType::String) {
        return expr;
    }
    // Anything that already errored upstream — pass through untouched
    // so we don't emit a duplicate diagnostic.
    if matches!(expr.ty, HirType::Error) {
        return expr;
    }
    // Use the canonical FFI names from `axle_common::abi::stdlib_text`
    // — the stdlib only exports the `__`-prefixed forms (the leading
    // underscores mark them as internal-prefix names that user code
    // can't shadow). Routing through unprefixed `"i32ToString"`
    // silently misses every lookup and `ensure_string` falls through
    // its lenient branch, leaving an i32 reaching `__string_concat`
    // as ptr (caught by the fuzz harness on `"x" + n`).
    use axle_common::abi::stdlib_text as text_sym;
    let stringify_fn = match &expr.ty {
        HirType::I8 | HirType::I16 | HirType::I32 => Some(text_sym::I32_TO_STRING),
        HirType::I64 => Some(text_sym::I64_TO_STRING),
        HirType::F32 | HirType::F64 => Some(text_sym::F64_TO_STRING),
        HirType::Bool => Some(text_sym::BOOL_TO_STRING),
        _ => None,
    };
    let Some(fn_name) = stringify_fn else {
        let found = ctx.pretty_type(&expr.ty);
        ctx.err(SemanticError::string_concat_non_string(&found, expr.span));
        let span = expr.span;
        return ctx.make_error(span, HirType::String);
    };
    // Pull the stringify helper from `std/text` into scope. Safe to
    // call when already registered — `free_function::synthesize`
    // is idempotent on a hit.
    crate::hir_builder::stdlib_class::synthesize(ctx, fn_name, expr.span);
    let Some(fid) = ctx.naming.ids.lookup_function(fn_name) else {
        // Stdlib metadata didn't ship the helper — the running
        // compilation unit is either the stdlib itself
        // (bootstrap, empty metadata) or a test driver that opted
        // out of the prelude. Pass the operand through untouched
        // so we preserve the prior (lenient) behaviour; downstream
        // codegen still produces broken output for these sites,
        // but stdlib bootstrap code that touches this path is
        // already unreachable (dead-stub throws preceding the
        // concat).
        return expr;
    };
    let span = expr.span;
    let mut arg = expr;
    // The stringify helpers take their natural-width type. Widen
    // smaller ints (`i8`/`i16` → `i32`) so the call's arity / arg
    // typing matches the `i32ToString(i32)` declaration; otherwise
    // the assignability checker would reject the cast at the call
    // site. Float widening for `f32` is symmetric.
    if matches!(arg.ty, HirType::I8 | HirType::I16) {
        let prev_ty = arg.ty.clone();
        arg = ctx.make_expr(
            arg.span,
            HirType::I32,
            HirExprKind::Cast(axle_hir::HirCastExpr {
                expr: Box::new(arg),
                to: HirType::I32,
                kind: axle_hir::CastKind::IntWidening,
            }),
        );
        let _ = prev_ty;
    } else if matches!(arg.ty, HirType::F32) {
        arg = ctx.make_expr(
            arg.span,
            HirType::F64,
            HirExprKind::Cast(axle_hir::HirCastExpr {
                expr: Box::new(arg),
                to: HirType::F64,
                kind: axle_hir::CastKind::FloatWidening,
            }),
        );
    }
    ctx.make_expr(
        span,
        HirType::String,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(fid),
            args: vec![arg],
            callee_span: span,
            effect: Default::default(),
        }),
    )
}

/// Lower a template string (`StringInterpolation`) into a
/// `StringConcat` of its parts. Literal segments become
/// interned `StringLiteral`s; embedded expressions are converted
/// recursively and pushed through [`ensure_string`] so non-string
/// operands acquire the same `*ToString` stringify wrapper that
/// `"a" + 42` gets via [`concat_two`]. Without this, an i32
/// expression inside `f"${...}"` reaches codegen unwrapped and
/// surfaces as "Call parameter type does not match function
/// signature!" (i32 passed where ptr expected at
/// `__string_concat`) — caught by the fuzz harness on a mutated
/// interpolation site.
pub(crate) fn from_interpolation(ctx: &mut LowerCtx, parts: &[StringPart], span: Span) -> HirExpr {
    let hir_parts: Vec<HirExpr> = parts
        .iter()
        .map(|part| match part {
            StringPart::Literal(s) => literals::string_literal(ctx, s, span),
            StringPart::Expression(expr) => {
                let lowered = crate::hir_builder::expr::convert_expression(ctx, expr);
                ensure_string(ctx, lowered)
            }
        })
        .collect();
    ctx.make_expr(
        span,
        HirType::String,
        HirExprKind::StringConcat { parts: hir_parts },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn concat_two_strings() {
        let mut ctx = LowerCtx::new();
        let a = literals::string_literal(&mut ctx, "a", sp());
        let b = literals::string_literal(&mut ctx, "b", sp());
        let e = concat_two(&mut ctx, a, b, sp());
        assert_eq!(e.ty, HirType::String);
        let HirExprKind::StringConcat { parts } = e.kind else {
            panic!("expected StringConcat");
        };
        assert_eq!(parts.len(), 2);
    }

    #[test]
    fn from_interpolation_lowers_literal_and_expression() {
        use axle_ast::{Expression, ExpressionKind, NodeId};
        let mut ctx = LowerCtx::new();
        let parts = vec![
            StringPart::Literal("hello ".to_string()),
            StringPart::Expression(Box::new(Expression::new(
                ExpressionKind::IntLiteral(1),
                sp(),
                NodeId::new(0),
            ))),
        ];
        let e = from_interpolation(&mut ctx, &parts, sp());
        assert_eq!(e.ty, HirType::String);
        let HirExprKind::StringConcat { parts } = e.kind else {
            panic!("expected StringConcat");
        };
        assert_eq!(parts.len(), 2);
        assert!(matches!(parts[0].kind, HirExprKind::StringLiteral(_)));
        assert!(matches!(parts[1].kind, HirExprKind::IntLiteral(1)));
    }
}
