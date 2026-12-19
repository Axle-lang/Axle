//! `expr as T`, `expr is T`, `expr !is T`.
//!
//! The HIR `Cast` variant carries a [`CastKind`] that tells codegen
//! which LLVM instruction to emit (integer widen / truncate,
//! float-to-int, up / downcast, …). Picking the right kind requires
//! both the source and target types to be known, and [`CastKind::between`]
//! is the door that picks — including the pairs it refuses, which it
//! answers `None` for so the caller can diagnose.
//!
//! `TypeCheck` is positive-only — `!is` is parsed as
//! `Unary(LogicalNot, TypeCheck(..))` by the infix handler, so a
//! negation is the logical-not of a positive check rather than a
//! distinct node shape, and the lowered `HirTypeCheck` carries no
//! negation flag.

use axle_diagnostics::Span;
use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_interval::Interval;

use axle_ast::expression::Expression as AstExpression;
use axle_ast::types::AxleType;
use axle_hir::expr::{HirCastExpr, HirExpr, HirExprKind, HirTypeCheck};

use super::cast_classify::{
    classify_user_cast, nullable_value_cast, UserCastReject, UserCastVerdict,
};
use super::fn_ptr_cast;
use crate::error::msg::narrowing;
use crate::error::SemanticError;
use crate::hir_builder::bounds::infer::infer_range;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::types::resolve_type;

pub(crate) fn cast(
    ctx: &mut LowerCtx,
    inner: &AstExpression,
    target: &AxleType,
    span: Span,
) -> HirExpr {
    let source = convert_expression(ctx, inner);
    let to = resolve_type(ctx, target, span);
    // A cast says what a value is, not that it belongs to a window: a bounded
    // target would put a value into the contract without the proof every store
    // owes it. The base integer stands in so the rest of the tree keeps its type.
    if to.declared_window().is_some() {
        let rendered = ctx.pretty_type(&to);
        ctx.err(SemanticError::cast_into_bounded(&rendered, span));
        return ctx.make_error(span, to.into_peeled_bounds());
    }
    // Source already diagnosed upstream — don't cascade a spurious `invalid
    // cast: <error> as T`. The sentinel is the Error *kind* (an unresolved
    // identifier is an `Error` node carrying a `Unit` recovery type), so key on
    // the kind as well as the type.
    if matches!(source.kind, HirExprKind::Error) || matches!(source.ty, HirType::Error) {
        return ctx.make_error(span, to);
    }
    // A `void`/`Unit` operand has no value to cast. The common cause is a
    // call to a function with no `: T` return clause (which defaults to
    // `void`) — point at that instead of the generic "invalid cast", which
    // misleadingly blames the cast site rather than the missing return type.
    if matches!(source.ty, HirType::Unit) {
        let to_p = ctx.pretty_type(&to);
        // Name the callee when the void operand is a call — the usual case
        // (`floorToInt(...) as i32` where `floorToInt` has no return type),
        // so the fix points at the function even when it lives in another
        // file whose own return-mismatch diagnostic the editor doesn't show.
        match callee_name(inner) {
            Some(name) => {
                ctx.err(SemanticError::cast_void_call_operand(name, &to_p, span));
            }
            None => ctx.err(SemanticError::cast_void_operand(&to_p, span)),
        }
        return ctx.make_error(span, to);
    }
    // `enum as <int>` unwraps the discriminant and reconciles its width to `to`
    // through codegen's single `match_int_width` point (sext / trunc), so the
    // stamped type and the produced width agree. Integer targets only; lets a
    // facade hand the raw tag to an `extern "C" fn`.
    if let HirType::User(id) = &source.ty {
        if ctx.program.is_enum_type(*id)
            && matches!(
                to,
                HirType::I8
                    | HirType::I16
                    | HirType::I32
                    | HirType::I64
                    | HirType::U8
                    | HirType::U16
                    | HirType::U32
                    | HirType::U64
            )
        {
            return ctx.make_expr(
                span,
                to.clone(),
                HirExprKind::Cast(HirCastExpr {
                    signedness: ScalarSignedness::default(),
                    expr: Box::new(source),
                    to,
                    kind: CastKind::EnumToInt,
                    narrowing_fit: Default::default(),
                }),
            );
        }
    }
    // `addr as extern "C" (A, B) => R` — the other half of the C boundary: a
    // `GetProcAddress` / `dlsym` / `vkGetInstanceProcAddr` returns an address
    // and nothing else, and this is what makes it callable. Nothing here can be
    // checked — the address may be null, of a different signature, or not code
    // at all — so it earns the same `unsafe` gate (E0707) as every raw-pointer
    // op. `fn_ptr_cast` owns the `ptr` ↔ thin C fn pair, one subject one gate.
    if let Some(e) = fn_ptr_cast::try_cast(ctx, &source, &to, span) {
        return e;
    }
    // A tagged `T | null` is an aggregate: no cast reinterprets it.
    if source.ty != to && nullable_value_cast(ctx, &source.ty, &to) {
        let (from_p, to_p) = ctx.pretty_pair(&source.ty, &to);
        ctx.err(SemanticError::invalid_cast(&from_p, &to_p, span));
        return ctx.make_error(span, to);
    }
    // User↔User goes through a hierarchy-aware classifier first, to tell an
    // upcast (safe Reinterpret) from a downcast (rejected unless a preceding `is`
    // narrowed the source) and from unrelated pairs (impossible match);
    // `CastKind::between` handles every other shape.
    let kind = match classify_user_cast(ctx, &source.ty, &to) {
        Some(UserCastVerdict::Reject(reason)) => {
            let (from_p, to_p) = ctx.pretty_pair(&source.ty, &to);
            match reason {
                UserCastReject::Downcast => ctx.err(SemanticError::downcast_without_is_proof(
                    &from_p, &to_p, span,
                )),
                UserCastReject::Unrelated => {
                    ctx.err(SemanticError::cast_unrelated_classes(&from_p, &to_p, span))
                }
            }
            return ctx.make_error(span, to);
        }
        Some(UserCastVerdict::Accept(k)) => Some(k),
        None => CastKind::between(&source.ty, &to),
    };
    // Unclassifiable casts (`42 as bool`, `"x" as i32`) get a
    // diagnostic rather than a silent LLVM bitcast — return an
    // error-typed node so downstream passes don't cascade.
    let Some(kind) = kind else {
        let (from_p, to_p) = ctx.pretty_pair(&source.ty, &to);
        ctx.err(SemanticError::invalid_cast(&from_p, &to_p, span));
        return ctx.make_error(span, to);
    };
    // Raw-pointer casts (`i64 → ptr<T>`, `ptr<T> → i64`, `ptr → ptr`,
    // `array → ptr`) defeat provenance and bounds tracking, so they are only
    // legal inside `unsafe`. The gate keys on the raw `HirType::Ptr` — managed
    // `T*` (HeapOwned / Shared) and class up/downcasts carry no `Ptr` and stay
    // safe.
    if !ctx.in_unsafe() && (matches!(source.ty, HirType::Ptr(_)) || matches!(to, HirType::Ptr(_))) {
        ctx.err(SemanticError::raw_ptr_op_outside_unsafe(
            "a `ptr` cast",
            span,
        ));
        return ctx.make_error(span, to);
    }
    if kind == CastKind::IntTruncation {
        report_provable_truncation(ctx, &source, &to, span);
    }
    ctx.make_expr(
        span,
        to.clone(),
        HirExprKind::Cast(HirCastExpr {
            signedness: ScalarSignedness::default(),
            expr: Box::new(source),
            to,
            kind,
            narrowing_fit: Default::default(),
        }),
    )
}

/// Report a narrowing `as` whose operand no value of the target's width can
/// represent.
///
/// `as` is the spelling for "narrow this", and the width it names is the
/// answer for every operand the analysis cannot bound — a parameter, a read,
/// an unbounded difference. What it is not is a way to silence a loss the
/// compiler can already prove: `let y : i8 = 300 as i8` is the same defect as
/// `let y : i8 = 300`, which sema rejects one line higher, and lowering a
/// type is only a safe operation if the proof travels with the value.
///
/// The window is the target's **width read either way**, not its declared
/// signedness. `0xFF as i8` is how a byte is written and loses nothing — the
/// eight bits arrive intact and the author asked to read them signed — so the
/// rule cannot be "fits `i8`". It is "is some value of this width", and `300`
/// is not one.
///
/// Reported only when **every** value the operand can take misses that
/// window: an operand that fits on some path truncates as `as` says it does.
/// The range comes from [`infer_range`], the same proof bounds-check elision
/// reads, so an operand it cannot bound is silent here.
fn report_provable_truncation(ctx: &mut LowerCtx, source: &HirExpr, to: &HirType, span: Span) {
    let Some(kind) = to.int_kind() else {
        return;
    };
    // The window and the overlap test are the kernel's lattice, not a second
    // spelling: the target's two readings joined, "provably out of range" = the
    // meet is ⊥. An operand's own ⊥ is dead code, so destructure before the meet.
    let window = Interval::of_kind(kind).join(Interval::of_kind(kind.flip_sign()));
    let (Interval::Range { lo, hi }, Interval::Range { lo: wlo, hi: whi }) = (
        infer_range(source, &ctx.fn_ctx.bounds_scope).to_interval(),
        window,
    ) else {
        return;
    };
    if !Interval::range(lo, hi).meet(window).is_empty() {
        return;
    }
    ctx.err(SemanticError::narrowing_cast_out_of_range(
        &narrowing::proven_range(lo, hi),
        to,
        kind.bits(),
        (wlo, whi),
        span,
    ));
}

/// The callee name of a call expression — `floorToInt` in
/// `floorToInt(...)`, the method name in `x.m(...)` — for a pointed
/// void-operand cast diagnostic. `None` for any non-call operand.
fn callee_name(inner: &AstExpression) -> Option<&str> {
    use axle_ast::expression::ExpressionKind;
    match &inner.kind {
        ExpressionKind::FunctionCall { callee, .. } => match &callee.kind {
            ExpressionKind::Identifier(name) => Some(name),
            _ => None,
        },
        ExpressionKind::MethodCall { method, .. } => Some(method),
        _ => None,
    }
}

pub(crate) fn type_check(
    ctx: &mut LowerCtx,
    inner: &AstExpression,
    against: &AxleType,
    span: Span,
) -> HirExpr {
    let source = convert_expression(ctx, inner);
    // Source already diagnosed upstream — don't cascade. The error
    // sentinel is the Error *kind* (an unresolved identifier carries a
    // `Unit` recovery type). `is` always yields a `Bool`, so the
    // recovery node keeps that type.
    if matches!(source.kind, HirExprKind::Error) || matches!(source.ty, HirType::Error) {
        return ctx.make_error(span, HirType::Bool);
    }
    // `TypeCheck.against` requires a `TypeId`; only user types carry
    // one. Primitive / structural targets (`x is i32`, `x is (int,int)`)
    // are rejected here rather than falling back to a sentinel id
    // that would silently reference whichever type occupies slot 0.
    let resolved = resolve_type(ctx, against, span);
    // Peel pointer / nullable / arena wrappers — `x is Dog` / `x is Dog*` /
    // `x is Dog?` all resolve to the underlying class id. The hierarchy walker
    // on the codegen side reads the runtime tag through the receiver pointer
    // regardless of the static wrapper shape.
    let against_id = match resolved.peel_class_id() {
        Some(id) => id,
        None => {
            let found = ctx.pretty_type(&resolved);
            ctx.err(SemanticError::is_op_non_user_type(&found, span));
            return ctx.make_error(span, HirType::Bool);
        }
    };
    ctx.make_expr(
        span,
        HirType::Bool,
        HirExprKind::TypeCheck(HirTypeCheck {
            expr: Box::new(source),
            against: against_id,
        }),
    )
}

#[cfg(test)]
#[path = "type_ops_tests.rs"]
mod tests;
