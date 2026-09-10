//! String concatenation — `"a" + "b"` and `f"hello ${name}"`.
//!
//! Both shapes lower to the first-class `StringConcat` HIR variant
//! so codegen can emit a single runtime call rather than walking a
//! left-leaning `Binary(Add)` chain.

use axle_ast::expression::StringPart;
use axle_diagnostics::Span;
use axle_hir::{CastKind, ScalarSignedness};
use axle_hir::{HirCallTarget, HirExpr, HirExprKind, HirType};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::leaves::literals;
use crate::hir_builder::{expr, stdlib_class};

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
/// numeric / bool types, wraps the expression in a `HirCall`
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
    // The stdlib only exports the `__`-prefixed stringify symbols (the
    // leading underscores mark them as internal names user code can't
    // shadow); an unprefixed lookup would silently miss, leaving the raw
    // i32 to reach `__string_concat` as a pointer. Use the canonical
    // names from `axle_common::abi::stdlib_text`.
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
    stdlib_class::synthesize(ctx, fn_name, expr.span);
    let Some(fid) = ctx.naming.ids.lookup_function(fn_name) else {
        // Stdlib metadata didn't ship the helper — the running
        // compilation unit is either the stdlib itself
        // (bootstrap, empty metadata) or a test driver that opted
        // out of the prelude. Pass the operand through untouched so
        // the coercion is lenient here; downstream codegen still
        // produces broken output for these sites, but stdlib
        // bootstrap code that touches this path is unreachable
        // (a dead-stub throw precedes the concat).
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
        arg = ctx.make_expr(
            arg.span,
            HirType::I32,
            HirExprKind::Cast(axle_hir::HirCastExpr {
                signedness: ScalarSignedness::default(),
                expr: Box::new(arg),
                to: HirType::I32,
                kind: CastKind::IntWidening,
                narrowing_fit: Default::default(),
            }),
        );
    } else if matches!(arg.ty, HirType::F32) {
        arg = ctx.make_expr(
            arg.span,
            HirType::F64,
            HirExprKind::Cast(axle_hir::HirCastExpr {
                signedness: ScalarSignedness::default(),
                expr: Box::new(arg),
                to: HirType::F64,
                kind: CastKind::FloatWidening,
                narrowing_fit: Default::default(),
            }),
        );
    }
    ctx.make_call(
        span,
        HirType::String,
        HirCallTarget::Function(fid),
        vec![arg],
        span,
    )
}

/// Lower a template string (`StringInterpolation`) into a
/// `StringConcat` of its parts. Literal segments become interned
/// `StringLiteral`s; embedded expressions are converted recursively and
/// pushed through [`ensure_string`] so non-string operands acquire the
/// same `*ToString` wrapper `"a" + 42` gets via [`concat_two`] —
/// otherwise a raw i32 reaches `__string_concat` where a ptr is expected.
pub(crate) fn from_interpolation(ctx: &mut LowerCtx, parts: &[StringPart], span: Span) -> HirExpr {
    let hir_parts: Vec<HirExpr> = parts
        .iter()
        .map(|part| match part {
            StringPart::Literal(s) => literals::string_literal(ctx, s, span),
            StringPart::Expression(expr) => {
                let lowered = expr::convert_expression(ctx, expr);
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
    use crate::error::ErrorCode;
    use crate::tests::analyze_code;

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

    /// Register a stub `HirFunction` named `fn_name` in `ctx.program` /
    /// `ctx.naming.ids`, exactly as `stdlib_class::synthesize` would have
    /// left it. `ensure_string` only needs the name resolvable through
    /// `ctx.naming.ids.lookup_function`; the body/kind is irrelevant to
    /// this unit test.
    fn register_stringify_stub(ctx: &mut LowerCtx, fn_name: &str) {
        let fid = ctx.program.push_function(axle_hir::HirFunction {
            name: fn_name.to_string(),
            ..Default::default()
        });
        ctx.naming.ids.insert_function(fn_name.to_string(), fid);
    }

    /// `i8` / `i16` operands are widened to `i32` (`CastKind::IntWidening`)
    /// BEFORE the `i32ToString` call, so the call's arity matches the
    /// stdlib declaration (`i32ToString(i32)`).
    #[test]
    fn test_ensure_string_widens_i8_to_i32_before_stringify_call() {
        use axle_common::abi::stdlib_text as text_sym;
        let mut ctx = LowerCtx::new();
        register_stringify_stub(&mut ctx, text_sym::I32_TO_STRING);
        let operand = ctx.make_expr(sp(), HirType::I8, HirExprKind::IntLiteral(5));
        let got = ensure_string(&mut ctx, operand);
        assert_eq!(got.ty, HirType::String);
        let HirExprKind::Call(call) = &got.kind else {
            panic!("expected a stringify Call, got {:?}", got.kind);
        };
        let arg = call
            .args
            .first()
            .expect("stringify call must carry the widened arg");
        let HirExprKind::Cast(c) = &arg.kind else {
            panic!(
                "expected the i8 arg to be wrapped in a widening Cast, got {:?}",
                arg.kind
            );
        };
        assert_eq!(c.to, HirType::I32);
        assert!(matches!(c.kind, CastKind::IntWidening));
        assert!(ctx.errors.is_empty());
    }

    /// `f32` is widened to `f64` before `f64ToString`, symmetric with the
    /// `i8`/`i16` int-widening case.
    #[test]
    fn test_ensure_string_widens_f32_to_f64_before_stringify_call() {
        use axle_common::abi::stdlib_text as text_sym;
        let mut ctx = LowerCtx::new();
        register_stringify_stub(&mut ctx, text_sym::F64_TO_STRING);
        let operand = ctx.make_expr(sp(), HirType::F32, HirExprKind::FloatLiteral(1.5));
        let got = ensure_string(&mut ctx, operand);
        let HirExprKind::Call(call) = &got.kind else {
            panic!("expected a stringify Call, got {:?}", got.kind);
        };
        let arg = call
            .args
            .first()
            .expect("stringify call must carry the widened arg");
        let HirExprKind::Cast(c) = &arg.kind else {
            panic!(
                "expected the f32 arg to be wrapped in a widening Cast, got {:?}",
                arg.kind
            );
        };
        assert_eq!(c.to, HirType::F64);
        assert!(matches!(c.kind, CastKind::FloatWidening));
    }

    /// `bool` stringifies through `boolToString` with NO widening cast
    /// (bool already matches the stdlib helper's declared width) — the
    /// arg the call carries is the ORIGINAL operand, untouched.
    #[test]
    fn test_ensure_string_bool_operand_needs_no_widening_cast() {
        use axle_common::abi::stdlib_text as text_sym;
        let mut ctx = LowerCtx::new();
        register_stringify_stub(&mut ctx, text_sym::BOOL_TO_STRING);
        let operand = ctx.make_expr(sp(), HirType::Bool, HirExprKind::BoolLiteral(true));
        let got = ensure_string(&mut ctx, operand);
        let HirExprKind::Call(call) = &got.kind else {
            panic!("expected a stringify Call, got {:?}", got.kind);
        };
        let arg = call
            .args
            .first()
            .expect("stringify call must carry the arg");
        assert!(
            matches!(arg.kind, HirExprKind::BoolLiteral(true)),
            "a bool operand needs no widening cast, got {:?}",
            arg.kind
        );
    }

    /// An already-`String`-typed operand passes through `ensure_string`
    /// unchanged — the no-op fast path every concat's own operands hit.
    #[test]
    fn test_ensure_string_already_string_is_noop() {
        let mut ctx = LowerCtx::new();
        let s = literals::string_literal(&mut ctx, "hi", sp());
        let HirExprKind::StringLiteral(orig_id) = s.kind else {
            panic!("expected a StringLiteral fixture");
        };
        let got = ensure_string(&mut ctx, s);
        match got.kind {
            HirExprKind::StringLiteral(id) => assert_eq!(id, orig_id),
            other => panic!("expected the same StringLiteral unchanged, got {other:?}"),
        }
        assert!(ctx.errors.is_empty());
    }

    /// An already-errored (`HirType::Error`) operand passes through
    /// unchanged too — no duplicate diagnostic stacked on top of the
    /// upstream one.
    #[test]
    fn test_ensure_string_error_typed_operand_is_noop_no_duplicate_diagnostic() {
        let mut ctx = LowerCtx::new();
        let err_expr = ctx.make_error(sp(), HirType::Error);
        let got = ensure_string(&mut ctx, err_expr);
        assert_eq!(got.ty, HirType::Error);
        assert!(
            ctx.errors.is_empty(),
            "an already-errored operand must not stack a second diagnostic"
        );
    }

    /// A stringifiable-typed operand (`i32`) whose helper name is NOT
    /// registered in `ctx.naming.ids` (stdlib bootstrap / a test driver
    /// that opted out of the prelude) passes through UNCHANGED — the
    /// documented lenient fallback, not an error.
    #[test]
    fn test_ensure_string_unregistered_stringify_helper_passes_through_leniently() {
        let mut ctx = LowerCtx::new();
        let operand = ctx.make_expr(sp(), HirType::I32, HirExprKind::IntLiteral(7));
        let got = ensure_string(&mut ctx, operand);
        assert!(
            matches!(got.kind, HirExprKind::IntLiteral(7)),
            "with no registered i32ToString, the operand must pass through untouched, got {:?}",
            got.kind
        );
        assert_eq!(
            got.ty,
            HirType::I32,
            "the lenient path does not retype the operand"
        );
        assert!(ctx.errors.is_empty());
    }

    /// `"v=" + foo` where `foo` is a class instance — no stringify path
    /// exists for a `User` type, so `ensure_string` rejects it with
    /// `string_concat_non_string` (E0001) rather than silently emitting a
    /// call to a nonexistent stringify symbol.
    #[test]
    fn test_concat_non_coercible_operand_errors() {
        let src = "\
class Foo {\n\
    constructor() {}\n\
}\n\
fn f() : string {\n\
    let x : Foo = new Foo();\n\
    return \"v=\" + x;\n\
}\n\
";
        let errs = analyze_code(src).expect_err("concatenating a class instance must fail");
        assert!(
            errs.iter().any(|e| e.code == ErrorCode::E0001),
            "expected E0001 (string_concat_non_string), got {errs:#?}"
        );
    }
}
