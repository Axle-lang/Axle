//! The store check of a bounded slot — what keeps `i32<0..28>` true.
//!
//! Pipeline role: the last step of [`super::into_slot`], which every boundary
//! with a declared type goes through (a `let`, an assignment, an argument, a
//! field, a `return`). Entry: the value already in the shape of the slot's base
//! integer. Exit: the value itself when the window provably holds it, a refusal
//! when it provably cannot, otherwise the value wrapped in a checked narrowing
//! whose target is the bounded type.
//!
//! The wrapper marks an **unproven store**; it is never a run-time check, because
//! a bounded type is a contract proven at compile time. The window proof
//! (`hir_analyses::range::window`) withdraws it when the operand's interval fits
//! the window, and the contract check (`hir_checks::window_contract`) refuses
//! every wrapper left (`E0820`), so none reaches codegen.
//!
//! Because *every* store goes through here, a read of the slot may assume the
//! window — which is what lets the interval domain seed a bounded parameter and
//! keep a bounded local's declared range.

use axle_diagnostics::Span;
use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_interval::arith_fit::{value_verdict, FitVerdict, ValueObligation, Window};
use axle_interval::Interval;

use axle_hir::expr::{HirCastExpr, HirExpr, HirExprKind};
use axle_hir::stmt::HirBlock;

use crate::error::SemanticError;
use crate::hir_builder::bounds::infer::infer_range;
use crate::hir_builder::ctx::LowerCtx;

use super::into_slot::widen_for_numeric_slot;

/// `value` as stored into a slot of type `declared`: unchanged when `declared`
/// has no window or the window provably holds the value.
pub(crate) fn check_into_window(ctx: &mut LowerCtx, value: HirExpr, declared: &HirType) -> HirExpr {
    let Some(declared_window) = declared.declared_window() else {
        return value;
    };
    // `null`, an already-diagnosed value, a float: the slot's own assignability
    // gate answers for those.
    let Some(kind) = value.ty.int_kind() else {
        return value;
    };
    // A reversed declaration is refused where the type is written; reading one
    // here as "nothing fits" leaves the store marked, which the contract check
    // refuses, rather than waving it through.
    let Some(window) = declared_window.window() else {
        return checked_narrowing(ctx, value, declared);
    };
    let proven = infer_range(&value, &ctx.fn_ctx.bounds_scope).to_interval();
    if fits(proven, window) {
        return value;
    }
    if let Some(constant) = single_value(proven) {
        let name = ctx.pretty_type(declared);
        ctx.err(SemanticError::constant_outside_window(
            constant, &name, value.span,
        ));
        return value;
    }
    // A value whose own type cannot leave the window needs no check: `u8` into
    // `i32<0..300>`.
    if fits(Interval::of_kind(kind), window) {
        return value;
    }
    checked_narrowing(ctx, value, declared)
}

/// `body` whose tail expression — the implicit `return` of a function body — is
/// stored into the result slot `declared` like an explicit `return` is.
///
/// A tail of another integer type that widens into the slot's base is widened
/// first, as an explicit `return` widens it, so the window holds it to the same
/// proof. One that does not widen keeps its type for the return-type check to
/// refuse.
pub(crate) fn check_tail_into_window(
    ctx: &mut LowerCtx,
    mut body: HirBlock,
    declared: &HirType,
) -> HirBlock {
    if declared.declared_window().is_none() {
        return body;
    }
    let Some(tail) = body.result.take() else {
        return body;
    };
    let base = declared.peel_bounds();
    let mut tail = *tail;
    widen_for_numeric_slot(ctx, &mut tail, base);
    let stored = match tail.ty == *base {
        true => check_into_window(ctx, tail, declared),
        false => tail,
    };
    body.result = Some(Box::new(stored));
    body
}

/// Whether every value of `interval` lies in `window`, ⊥ excluded — the one
/// door every store and conversion check asks.
pub(crate) fn fits(interval: Interval, window: Window) -> bool {
    value_verdict(&ValueObligation {
        value: interval,
        window,
    }) == FitVerdict::Proven
}

/// The one value `interval` holds, when it holds exactly one.
fn single_value(interval: Interval) -> Option<i128> {
    match interval {
        Interval::Range { lo, hi } if lo == hi => Some(lo),
        Interval::Range { .. } | Interval::Empty => None,
    }
}

/// `value` under the checked narrowing into the bounded type `declared`.
fn checked_narrowing(ctx: &mut LowerCtx, value: HirExpr, declared: &HirType) -> HirExpr {
    let span: Span = value.span;
    ctx.make_expr(
        span,
        declared.clone(),
        HirExprKind::Cast(HirCastExpr {
            // Never read: the proof withdraws this node or the program is refused,
            // and the plain conversion that stays is re-stamped by
            // `hir_analyses::scalar_signedness` off the operand type.
            signedness: ScalarSignedness::default(),
            expr: Box::new(value),
            to: declared.clone(),
            kind: CastKind::CheckedIntNarrowing,
            narrowing_fit: Default::default(),
        }),
    )
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ty::BoundedWindow;

    use super::*;
    use crate::error::ErrorCode;

    const LOW: i128 = 0;
    const HIGH: i128 = 27;

    fn slot() -> HirType {
        HirType::bounded(HirType::I32, BoundedWindow { lo: LOW, hi: HIGH })
    }

    fn literal(ctx: &mut LowerCtx, value: i128) -> HirExpr {
        ctx.make_expr(
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::IntLiteral(value),
        )
    }

    #[test]
    fn test_check_into_window_constant_inside_is_stored_as_is() {
        let mut ctx = LowerCtx::new();
        let value = literal(&mut ctx, 12);
        let stored = check_into_window(&mut ctx, value, &slot());
        assert!(matches!(stored.kind, HirExprKind::IntLiteral(12)));
        assert!(ctx.errors.is_empty(), "{:?}", ctx.errors);
    }

    #[test]
    fn test_check_into_window_constant_outside_is_refused() {
        let mut ctx = LowerCtx::new();
        let value = literal(&mut ctx, 28);
        let _ = check_into_window(&mut ctx, value, &slot());
        assert_eq!(ctx.errors.len(), 1, "{:?}", ctx.errors);
        assert_eq!(ctx.errors[0].code, ErrorCode::E0808);
    }

    #[test]
    fn test_check_into_window_plain_slot_is_untouched() {
        let mut ctx = LowerCtx::new();
        let value = literal(&mut ctx, 1_000);
        let stored = check_into_window(&mut ctx, value, &HirType::I32);
        assert!(matches!(stored.kind, HirExprKind::IntLiteral(1_000)));
        assert!(ctx.errors.is_empty());
    }
}
