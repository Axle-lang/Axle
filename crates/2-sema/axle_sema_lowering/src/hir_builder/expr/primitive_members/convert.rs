//! `T::from(x)`, `T::clamp(x)` and `T::exact(x)`: the three ways to convert a number
//! into an integer type when the value may not fit.
//!
//! | spelling | a value that does not fit | type |
//! |---|---|---|
//! | `T::from(x)` | `null` | always `T \| null` |
//! | `T::clamp(x)` | the nearest bound of `T` | `T` |
//! | `T::exact(x)` | a trap | `T` |
//!
//! The result type of `from` never depends on a proof: a program that compiles
//! with a value the compiler can show fits compiles the same when it cannot. A
//! proof only drops the runtime test, which the kernel's window obligation
//! decides (`value_verdict`), the one engine every conversion check asks.
//!
//! Sema picks the [`CastKind`]; codegen reads it and the fit stamp.

use axle_diagnostics::Span;
use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::{Conversion, HirType};
use axle_interval::arith_fit::Window;

use axle_ast::expression::{Expression as AstExpression, PrimitiveTypeName};
use axle_hir::expr::{HirExpr, HirExprKind};

use super::{cast_node, hir_type_of};
use crate::error::SemanticError;
use crate::hir_builder::bounds::infer::infer_range;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::coerce::window_store;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::dispatch::calls::intrinsics::checked_narrow::checked_narrowing;

/// Which conversion a call names.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ConversionCall {
    /// `T::from(x)` — `null` when `x` does not fit.
    From,
    /// `T::clamp(x)` — the nearest bound when `x` does not fit.
    Clamp,
    /// `T::exact(x)` — a trap when `x` does not fit.
    Exact,
}

impl ConversionCall {
    /// The conversion a member name spells, or `None` for any other name.
    pub(super) fn named(method: &str) -> Option<Self> {
        match method {
            "from" => Some(ConversionCall::From),
            "clamp" => Some(ConversionCall::Clamp),
            "exact" => Some(ConversionCall::Exact),
            _ => None,
        }
    }

    /// The member name, for a diagnostic.
    fn spelling(self) -> &'static str {
        match self {
            ConversionCall::From => "from",
            ConversionCall::Clamp => "clamp",
            ConversionCall::Exact => "exact",
        }
    }
}

/// What the converted value is, as far as a conversion is concerned.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SourceClass {
    Integer,
    Float,
    Other,
}

impl SourceClass {
    fn of(ty: &HirType) -> Self {
        match (ty.is_integer(), ty.is_float()) {
            (true, _) => SourceClass::Integer,
            (false, true) => SourceClass::Float,
            (false, false) => SourceClass::Other,
        }
    }
}

/// Lower `<name>.<call>(args)`.
pub(super) fn lower(
    ctx: &mut LowerCtx,
    name: PrimitiveTypeName,
    call: ConversionCall,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let [argument] = args else {
        ctx.err(SemanticError::conversion_argument_count(
            name.spelling(),
            call.spelling(),
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Error);
    };
    let target = hir_type_of(name);
    // The operand is lowered before the target is judged, so a mistake inside it
    // is reported in the same run as a mistake in the call.
    let source = convert_expression(ctx, argument);
    if matches!(source.kind, HirExprKind::Error) || matches!(source.ty, HirType::Error) {
        return ctx.make_error(span, HirType::Error);
    }
    let class = SourceClass::of(&source.ty);
    match (call, &target) {
        (ConversionCall::From, HirType::Char) => char_from(ctx, source, class, span),
        _ if target.is_integer() => into_integer(ctx, call, class, target, source, span),
        _ => {
            ctx.err(SemanticError::conversion_target_unsupported(
                name.spelling(),
                call.spelling(),
                span,
            ));
            ctx.make_error(span, HirType::Error)
        }
    }
}

/// `char::from(n)`: the character `n` names, `null` when `n` is no code point.
fn char_from(ctx: &mut LowerCtx, source: HirExpr, class: SourceClass, span: Span) -> HirExpr {
    if class != SourceClass::Integer {
        return not_a_number(ctx, "char", ConversionCall::From, &source, span);
    }
    let nullable = HirType::Nullable(Box::new(HirType::Char));
    let cast = cast_node(source, nullable.clone(), CastKind::FallibleCodepoint);
    ctx.make_expr(span, nullable, HirExprKind::Cast(cast))
}

/// A conversion into the integer type `target`, from a source of `class`.
fn into_integer(
    ctx: &mut LowerCtx,
    call: ConversionCall,
    class: SourceClass,
    target: HirType,
    source: HirExpr,
    span: Span,
) -> HirExpr {
    match (call, class) {
        (_, SourceClass::Other) => {
            let target_name = ctx.pretty_type(&target);
            not_a_number(ctx, &target_name, call, &source, span)
        }
        (ConversionCall::Exact, SourceClass::Float) => {
            let (target_name, found) = ctx.pretty_pair(&target, &source.ty);
            ctx.err(SemanticError::conversion_exact_of_float(
                &target_name,
                &found,
                span,
            ));
            ctx.make_error(span, target)
        }
        (ConversionCall::From, SourceClass::Integer) => {
            fallible(ctx, source, target, CastKind::FallibleIntNarrowing, span)
        }
        (ConversionCall::From, SourceClass::Float) => {
            fallible(ctx, source, target, CastKind::FallibleFloatToInt, span)
        }
        // A float converts to an integer by saturating, a NaN reading as `0`:
        // the conversion `as` already is, which is exactly what `clamp` means.
        (ConversionCall::Clamp, SourceClass::Float) => {
            plain(ctx, source, target, CastKind::FloatToInt, span)
        }
        (ConversionCall::Clamp, SourceClass::Integer) => clamp_integer(ctx, source, target, span),
        (ConversionCall::Exact, SourceClass::Integer) => exact_integer(ctx, source, target, span),
    }
}

/// `T::from(x)` with a source the cast kind `kind` reads: `T | null`, the test
/// dropped when the kernel proves the operand inside `T`.
fn fallible(
    ctx: &mut LowerCtx,
    source: HirExpr,
    target: HirType,
    kind: CastKind,
    span: Span,
) -> HirExpr {
    let nullable = HirType::Nullable(Box::new(target.clone()));
    proven_cast(ctx, source, &target, nullable, kind, span)
}

/// `T::clamp(x)` for an integer `x`: a plain conversion when `T` holds every
/// value of the source, a saturating one otherwise.
fn clamp_integer(ctx: &mut LowerCtx, source: HirExpr, target: HirType, span: Span) -> HirExpr {
    widen_or(ctx, source, target, span, |ctx, source, target, span| {
        let result = target.clone();
        proven_cast(
            ctx,
            source,
            &target,
            result,
            CastKind::SaturatingIntNarrowing,
            span,
        )
    })
}

/// `T::exact(x)` for an integer `x`: a plain conversion when `T` holds every
/// value of the source, the trapping narrowing otherwise.
fn exact_integer(ctx: &mut LowerCtx, source: HirExpr, target: HirType, span: Span) -> HirExpr {
    widen_or(ctx, source, target, span, checked_narrowing)
}

/// The plain widening when `target` holds every value of the integer `source`,
/// `narrow`'s answer otherwise.
fn widen_or(
    ctx: &mut LowerCtx,
    source: HirExpr,
    target: HirType,
    span: Span,
    narrow: impl FnOnce(&mut LowerCtx, HirExpr, HirType, Span) -> HirExpr,
) -> HirExpr {
    match source.ty.conversion(&target) == Conversion::Lossless {
        true => widen(ctx, source, target, span),
        false => narrow(ctx, source, target, span),
    }
}

/// A cast of `kind` from `source` whose type is `result`, with its run-time test
/// dropped when the kernel proves the operand inside the window of the integer
/// type `window_of`. A float has no interval to test against the window: only an
/// integer operand can be proven inside it.
fn proven_cast(
    ctx: &mut LowerCtx,
    source: HirExpr,
    window_of: &HirType,
    result: HirType,
    kind: CastKind,
    span: Span,
) -> HirExpr {
    let proven = source.ty.is_integer() && proven_to_fit(ctx, &source, window_of);
    let mut cast = cast_node(source, result.clone(), kind);
    if proven {
        cast.settle_value_fit(true);
    }
    ctx.make_expr(span, result, HirExprKind::Cast(cast))
}

/// The conversion of an integer into a type that holds all of it — what an
/// implicit conversion would have built, the cast kind coming from the one
/// classifier `as` reads.
fn widen(ctx: &mut LowerCtx, source: HirExpr, target: HirType, span: Span) -> HirExpr {
    match CastKind::between(&source.ty, &target) {
        Some(kind) => plain(ctx, source, target, kind, span),
        None => {
            let (from_p, to_p) = ctx.pretty_pair(&source.ty, &target);
            ctx.err(SemanticError::invalid_cast(&from_p, &to_p, span));
            ctx.make_error(span, target)
        }
    }
}

/// A cast of `kind` whose type is `target`.
fn plain(
    ctx: &mut LowerCtx,
    source: HirExpr,
    target: HirType,
    kind: CastKind,
    span: Span,
) -> HirExpr {
    let cast = cast_node(source, target.clone(), kind);
    ctx.make_expr(span, target, HirExprKind::Cast(cast))
}

/// Whether the interval proof shows every value of `source` inside `target`'s
/// window — the question [`value_verdict`] answers.
fn proven_to_fit(ctx: &LowerCtx, source: &HirExpr, target: &HirType) -> bool {
    let Some(kind) = target.int_kind() else {
        return false;
    };
    let value = infer_range(source, &ctx.fn_ctx.bounds_scope).to_interval();
    window_store::fits(value, Window::of_kind(kind))
}

/// The refusal for an argument that is not a number.
fn not_a_number(
    ctx: &mut LowerCtx,
    target: &str,
    call: ConversionCall,
    source: &HirExpr,
    span: Span,
) -> HirExpr {
    let found = ctx.pretty_type(&source.ty);
    ctx.err(SemanticError::conversion_source_not_numeric(
        target,
        call.spelling(),
        &found,
        span,
    ));
    ctx.make_error(span, HirType::Error)
}
