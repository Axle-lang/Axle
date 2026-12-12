//! String concatenation — `"a" + "b"` and `"hello ${name}"`.
//!
//! Both shapes lower to the first-class `StringConcat` HIR variant
//! so codegen can emit a single runtime call rather than walking a
//! left-leaning `Binary(Add)` chain.
//!
//! Every `StringConcat` leaves this module in normal form: nested
//! concatenations are spliced into one flat part list (so `a + b + c` is one
//! three-part node, which codegen joins in a single pass), and adjacent
//! compile-time-constant parts are merged into one `StringLiteral` (a
//! decimal `i32`/`i64` literal and a `bool` literal count as constant text,
//! exactly as the stdlib stringifiers would render them). A concatenation of
//! constants only is therefore a plain `StringLiteral`.
//!
//! A concatenation of anything else has **two parts or more**, always: a join
//! of one part would be the part itself, a buffer another name releases, so
//! codegen refuses it. A lone non-constant operand is therefore joined with an
//! empty tail, and the result is a fresh string.

use axle_diagnostics::Span;
use axle_hir_core::ops::CastKind;
use axle_hir_core::tables::primitive_methods;
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_ast::expression::StringPart;
use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};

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
    let lhs = operand_part(ctx, lhs);
    let rhs = operand_part(ctx, rhs);
    normal_form(ctx, vec![lhs, rhs], span)
}

/// The text `expr` evaluates to when it is known at compile time: a string
/// literal, a decimal `i32` / `i64` literal (the range check keeps the
/// rendering identical to the stdlib stringifier's, which sees the value at
/// its declared width), or a `bool` literal. Floats and chars are left to
/// the runtime formatter.
fn constant_text(ctx: &LowerCtx, expr: &HirExpr) -> Option<String> {
    match (&expr.kind, &expr.ty) {
        (HirExprKind::StringLiteral(id), _) => Some(ctx.program.string(*id).to_string()),
        (HirExprKind::IntLiteral(v), HirType::I32) if i32::try_from(*v).is_ok() => {
            Some(v.to_string())
        }
        (HirExprKind::IntLiteral(v), HirType::I64) if i64::try_from(*v).is_ok() => {
            Some(v.to_string())
        }
        (HirExprKind::BoolLiteral(b), HirType::Bool) => Some(b.to_string()),
        _ => None,
    }
}

/// One operand as a string part: a non-string constant becomes its literal
/// text directly (no stringify call), anything else goes through
/// [`ensure_string`].
fn operand_part(ctx: &mut LowerCtx, expr: HirExpr) -> HirExpr {
    if !matches!(expr.ty, HirType::String) {
        if let Some(text) = constant_text(ctx, &expr) {
            return literals::string_literal(ctx, &text, expr.span);
        }
    }
    ensure_string(ctx, expr)
}

/// Build the `StringConcat` for `operands`, flattened and with adjacent
/// constants merged (see the module doc).
///
/// Splicing a nested concatenation, on either side, keeps the left-to-right
/// order of every operand and evaluates each exactly once, and string
/// concatenation is associative, so the result is the same string.
fn normal_form(ctx: &mut LowerCtx, operands: Vec<HirExpr>, span: Span) -> HirExpr {
    let mut flat: Vec<HirExpr> = Vec::with_capacity(operands.len());
    for operand in operands {
        match operand.kind {
            HirExprKind::StringConcat { parts } => flat.extend(parts),
            _ => flat.push(operand),
        }
    }
    let mut merged: Vec<HirExpr> = Vec::with_capacity(flat.len());
    let mut run: Vec<(HirExpr, String)> = Vec::new();
    for part in flat {
        match constant_text(ctx, &part) {
            Some(text) => run.push((part, text)),
            None => {
                flush_constant_run(ctx, &mut run, &mut merged, span);
                merged.push(part);
            }
        }
    }
    flush_constant_run(ctx, &mut run, &mut merged, span);
    // No part at all is the empty text; a part-less `StringConcat` would be a
    // join of nothing for codegen to special-case.
    if merged.is_empty() {
        return literals::string_literal(ctx, "", span);
    }
    if merged.len() == 1 && matches!(merged[0].kind, HirExprKind::StringLiteral(_)) {
        return merged.remove(0);
    }
    // The empty tail keeps a lone non-literal part (`"${n}"`) a copy (module doc).
    if merged.len() == 1 {
        merged.push(literals::string_literal(ctx, "", span));
    }
    ctx.make_expr(
        span,
        HirType::String,
        HirExprKind::StringConcat { parts: merged },
    )
}

/// Move `run` (adjacent constant parts with their text) into `out` as a single
/// literal; a run of one is moved untouched.
fn flush_constant_run(
    ctx: &mut LowerCtx,
    run: &mut Vec<(HirExpr, String)>,
    out: &mut Vec<HirExpr>,
    span: Span,
) {
    match run.len() {
        0 => {}
        1 => out.extend(run.drain(..).map(|(part, _)| part)),
        _ => {
            let text: String = run.drain(..).map(|(_, text)| text).collect();
            out.push(literals::string_literal(ctx, &text, span));
        }
    }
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
    // The stringify symbol is the one the type's own `toString()` lowers to
    // (`primitive_methods`): interpolation and the method cannot disagree about
    // which types render, or how. `i8` / `i16` have no entry of their own and
    // widen to `i32`, whose renderer prints them identically.
    let widens_to_i32 = matches!(expr.ty, HirType::I8 | HirType::I16);
    let rendered_as = if widens_to_i32 {
        &HirType::I32
    } else {
        &expr.ty
    };
    let Some((fn_name, _)) = primitive_methods::numeric_method(rendered_as, "toString") else {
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
        // The metadata carries no helper here: this unit is the stdlib itself (bootstrap,
        // empty metadata) or a prelude-less test driver. Pass the operand through
        // so the coercion stays lenient; a stdlib-bootstrap site reaching here is
        // unreachable behind a dead-stub throw.
        return expr;
    };
    let span = expr.span;
    let mut arg = expr;
    // The stringify helpers take their natural-width type. Widen the small
    // ints so the call's arity / arg typing matches the `i32ToString(i32)`
    // declaration; otherwise the assignability checker would reject the cast
    // at the call site.
    if widens_to_i32 {
        arg = ctx.make_expr(
            arg.span,
            HirType::I32,
            HirExprKind::Cast(axle_hir::expr::HirCastExpr {
                signedness: ScalarSignedness::default(),
                expr: Box::new(arg),
                to: HirType::I32,
                kind: CastKind::IntWidening,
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
                operand_part(ctx, lowered)
            }
        })
        .collect();
    normal_form(ctx, hir_parts, span)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use crate::tests::analyze_code;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// A dynamic string operand: a `Param` typed `string`, so it is never constant.
    fn dynamic(ctx: &mut LowerCtx) -> HirExpr {
        ctx.make_expr(
            sp(),
            HirType::String,
            HirExprKind::Param(axle_hir_core::ids::ParamId::new(0)),
        )
    }

    fn literal_text(ctx: &LowerCtx, part: &HirExpr) -> String {
        let HirExprKind::StringLiteral(id) = part.kind else {
            panic!("expected a StringLiteral part, got {:?}", part.kind);
        };
        ctx.program.string(id).to_string()
    }

    #[test]
    fn test_concat_two_literals_folds_to_one_literal() {
        let mut ctx = LowerCtx::new();
        let a = literals::string_literal(&mut ctx, "a", sp());
        let b = literals::string_literal(&mut ctx, "b", sp());
        let e = concat_two(&mut ctx, a, b, sp());
        assert_eq!(e.ty, HirType::String);
        assert_eq!(literal_text(&ctx, &e), "ab");
    }

    #[test]
    fn test_concat_two_dynamic_operand_keeps_two_parts() {
        let mut ctx = LowerCtx::new();
        let a = literals::string_literal(&mut ctx, "a", sp());
        let b = dynamic(&mut ctx);
        let e = concat_two(&mut ctx, a, b, sp());
        let HirExprKind::StringConcat { parts } = e.kind else {
            panic!("expected StringConcat");
        };
        assert_eq!(parts.len(), 2);
    }

    /// `x + "a" + "b"` splices the left concat and merges the trailing
    /// constants: `[x, "ab"]`, with `x` still first.
    #[test]
    fn test_concat_two_chain_splices_and_merges_trailing_constants() {
        let mut ctx = LowerCtx::new();
        let x = dynamic(&mut ctx);
        let a = literals::string_literal(&mut ctx, "a", sp());
        let b = literals::string_literal(&mut ctx, "b", sp());
        let xa = concat_two(&mut ctx, x, a, sp());
        let e = concat_two(&mut ctx, xa, b, sp());
        let HirExprKind::StringConcat { parts } = e.kind else {
            panic!("expected StringConcat");
        };
        assert_eq!(parts.len(), 2);
        assert!(matches!(parts[0].kind, HirExprKind::Param(_)));
        assert_eq!(literal_text(&ctx, &parts[1]), "ab");
    }

    /// Four operands with a dynamic middle part flatten to one three-part
    /// node (`"a/" + 3` merged), the shape codegen joins in one pass.
    #[test]
    fn test_concat_two_four_part_chain_flattens_to_one_node() {
        let mut ctx = LowerCtx::new();
        let head = literals::string_literal(&mut ctx, "a/", sp());
        let three = ctx.make_expr(sp(), HirType::I32, HirExprKind::IntLiteral(3));
        let mid = dynamic(&mut ctx);
        let tail = literals::string_literal(&mut ctx, ".wav", sp());
        let left = concat_two(&mut ctx, head, three, sp());
        let left = concat_two(&mut ctx, left, mid, sp());
        let e = concat_two(&mut ctx, left, tail, sp());
        let HirExprKind::StringConcat { parts } = e.kind else {
            panic!("expected StringConcat");
        };
        assert_eq!(parts.len(), 3);
        assert_eq!(literal_text(&ctx, &parts[0]), "a/3");
        assert!(matches!(parts[1].kind, HirExprKind::Param(_)));
        assert_eq!(literal_text(&ctx, &parts[2]), ".wav");
    }

    /// A right-hand concatenation is spliced in place, so its operands keep
    /// their left-to-right position.
    #[test]
    fn test_concat_two_right_nested_concat_is_spliced_in_order() {
        let mut ctx = LowerCtx::new();
        let x = dynamic(&mut ctx);
        let y = dynamic(&mut ctx);
        let z = dynamic(&mut ctx);
        let yz = concat_two(&mut ctx, y, z, sp());
        let e = concat_two(&mut ctx, x, yz, sp());
        let HirExprKind::StringConcat { parts } = e.kind else {
            panic!("expected StringConcat");
        };
        assert_eq!(parts.len(), 3);
    }

    #[test]
    fn test_concat_two_bool_and_negative_range_i32_render_like_the_stringifier() {
        let mut ctx = LowerCtx::new();
        let t = ctx.make_expr(sp(), HirType::Bool, HirExprKind::BoolLiteral(true));
        let big = ctx.make_expr(sp(), HirType::I64, HirExprKind::IntLiteral(-9_000_000_000));
        let e = concat_two(&mut ctx, t, big, sp());
        assert_eq!(literal_text(&ctx, &e), "true-9000000000");
    }

    /// A float operand is left to the runtime formatter.
    #[test]
    fn test_concat_two_float_literal_is_not_folded() {
        let mut ctx = LowerCtx::new();
        let a = literals::string_literal(&mut ctx, "a", sp());
        let f = ctx.make_expr(sp(), HirType::F64, HirExprKind::FloatLiteral(1.5));
        let e = concat_two(&mut ctx, a, f, sp());
        assert!(matches!(e.kind, HirExprKind::StringConcat { .. }));
    }

    #[test]
    fn test_from_interpolation_folds_a_literal_and_a_constant_expression() {
        use axle_ast::expression::{Expression, ExpressionKind};
        use axle_ast::NodeId;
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
        assert_eq!(literal_text(&ctx, &e), "hello 1");
    }

    /// `f""` has no part; it is the empty literal, not a join of nothing.
    #[test]
    fn test_from_interpolation_empty_template_is_the_empty_literal() {
        let mut ctx = LowerCtx::new();
        let e = from_interpolation(&mut ctx, &[], sp());
        assert_eq!(e.ty, HirType::String);
        assert_eq!(literal_text(&ctx, &e), "");
    }

    /// The folded rendering at both ends of each width, and both booleans, is
    /// the text the stdlib stringifier prints.
    #[test]
    fn test_concat_two_folds_extreme_integers_and_booleans_to_decimal_text() {
        let mut ctx = LowerCtx::new();
        let int = |ty: HirType, v: i128| (ty, HirExprKind::IntLiteral(v));
        let cases = [
            (int(HirType::I32, i32::MAX.into()), "2147483647"),
            (int(HirType::I32, i32::MIN.into()), "-2147483648"),
            (int(HirType::I64, i64::MAX.into()), "9223372036854775807"),
            (int(HirType::I64, i64::MIN.into()), "-9223372036854775808"),
            ((HirType::Bool, HirExprKind::BoolLiteral(false)), "false"),
        ];
        for ((ty, kind), want) in cases {
            let prefix = literals::string_literal(&mut ctx, "", sp());
            let operand = ctx.make_expr(sp(), ty, kind);
            let e = concat_two(&mut ctx, prefix, operand, sp());
            assert_eq!(literal_text(&ctx, &e), want);
        }
    }

    /// Register a stub `HirFunction` named `fn_name` in `ctx.program` /
    /// `ctx.naming.ids`, exactly as `stdlib_class::synthesize` would have
    /// left it. `ensure_string` only needs the name resolvable through
    /// `ctx.naming.ids.lookup_function`; the body/kind is irrelevant to
    /// this unit test.
    fn register_stringify_stub(ctx: &mut LowerCtx, fn_name: &str) {
        let fid = ctx.program.push_function(axle_hir::program::HirFunction {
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

    /// Every type with a `toString()` renders through the symbol that method
    /// lowers to, and the operand reaches it at its own width: no cast, no
    /// detour through a signed or wider renderer (a `u64` above `i64::MAX` has
    /// no signed rendering).
    #[test]
    fn test_ensure_string_uses_the_to_string_symbol_of_each_primitive() {
        use axle_common::abi::stdlib_text as text_sym;
        let cases = [
            (HirType::F32, text_sym::F32_TO_STRING),
            (HirType::U8, text_sym::U8_TO_STRING),
            (HirType::U16, text_sym::U16_TO_STRING),
            (HirType::U32, text_sym::U32_TO_STRING),
            (HirType::U64, text_sym::U64_TO_STRING),
            (HirType::Char, text_sym::CHAR_TO_STRING),
        ];
        for (ty, symbol) in cases {
            let mut ctx = LowerCtx::new();
            register_stringify_stub(&mut ctx, symbol);
            let operand = ctx.make_expr(
                sp(),
                ty.clone(),
                HirExprKind::Param(axle_hir_core::ids::ParamId::new(0)),
            );
            let got = ensure_string(&mut ctx, operand);
            let HirExprKind::Call(call) = &got.kind else {
                panic!("{ty:?}: expected a stringify Call, got {:?}", got.kind);
            };
            assert!(
                matches!(call.args[0].kind, HirExprKind::Param(_)),
                "{ty:?}: the operand must reach {symbol} uncast, got {:?}",
                call.args[0].kind
            );
            assert!(ctx.errors.is_empty(), "{ty:?}: {:?}", ctx.errors);
        }
    }

    /// A lone non-constant operand is joined with an empty tail, so the result
    /// is a copy and never the operand itself.
    #[test]
    fn test_normal_form_lone_dynamic_operand_gains_an_empty_tail() {
        let mut ctx = LowerCtx::new();
        let x = dynamic(&mut ctx);
        let e = normal_form(&mut ctx, vec![x], sp());
        let HirExprKind::StringConcat { parts } = e.kind else {
            panic!("expected StringConcat");
        };
        assert_eq!(parts.len(), 2, "a one-part join would alias its operand");
        assert!(matches!(parts[0].kind, HirExprKind::Param(_)));
        assert_eq!(literal_text(&ctx, &parts[1]), "");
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
