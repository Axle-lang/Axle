//! The null test, and the choice it guards: `(v == null) ? null : <value>`.
//!
//! Safe navigation and the copy of a nullable place are both this choice.
//!
//! Entry: a read of the tested value, free of effects or already bound to a name, at its
//! declared nullable type. Exit: ordinary nodes, a comparison and a ternary.

use axle_diagnostics::Span;
use axle_hir_core::ops::CmpOp;
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_hir::expr::{HirCmpBinary, HirConditional, HirExpr, HirExprKind};

use super::literals;
use crate::hir_builder::ctx::LowerCtx;

/// `tested <op> null`.
pub(crate) fn compared_to_null(
    ctx: &mut LowerCtx,
    op: CmpOp,
    tested: HirExpr,
    span: Span,
) -> HirExpr {
    let null = literals::null_literal(ctx, span);
    ctx.make_expr(
        span,
        HirType::Bool,
        HirExprKind::CmpBinary(HirCmpBinary {
            op,
            lhs: Box::new(tested),
            rhs: Box::new(null),
            // A comparison with null reads neither: it tests a presence.
            unified_ty: HirType::Bool,
            signedness: ScalarSignedness::default(),
        }),
    )
}

/// `(tested == null) ? null : value`, typed `ty`.
pub(crate) fn null_or(
    ctx: &mut LowerCtx,
    tested: HirExpr,
    value: HirExpr,
    ty: HirType,
    span: Span,
) -> HirExpr {
    let is_null = compared_to_null(ctx, CmpOp::Eq, tested, span);
    let null = literals::null_literal(ctx, span);
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Ternary(HirConditional {
            cond: Box::new(is_null),
            then_expr: Box::new(null),
            else_expr: Box::new(value),
        }),
    )
}
