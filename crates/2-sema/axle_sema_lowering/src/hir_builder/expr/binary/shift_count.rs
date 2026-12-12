//! What a shift count means: `x << n` shifts by the low bits of `n`.
//!
//! LLVM's `shl` / `lshr` / `ashr` answer `poison` for a count at or past the
//! shifted type's width, so a count nothing bounds cannot reach one as
//! written. Axle's rule is Java's, C#'s and JavaScript's: the count is taken
//! modulo the width, which for the power-of-two widths an integer has is the
//! mask `n & (width - 1)`. A count that is negative at run time masks into the
//! same window rather than into a value the optimiser may assume unreachable.
//! A count written as a literal is refused instead — see [`confine`].
//!
//! The mask is inserted into the HIR here, so codegen transcribes a
//! confinement it reads rather than deciding a guard of its own (CONV-001) and
//! `--emit=hir` shows the count the program shifts by. On x86 the 32- and
//! 64-bit shift instructions mask their count already and the backend drops
//! the `and`; the narrower widths pay one instruction.

use axle_diagnostics::Span;
use axle_hir_core::ops::BitOp;
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::VectorShape;

use axle_hir::expr::{HirExpr, HirExprKind};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::vector_builtins::splat_lane_scalar;
use crate::hir_builder::expr::leaves::literals;

/// The count `shifted op count` shifts by, confined to `[0, width)`.
///
/// A **literal** count keeps its diagnostic and is handed back unmasked:
/// `1 << 32` is a mistake to report, not a shift to silently re-answer as
/// `1 << 0`. Every other count is masked.
///
/// Three shapes are handed back untouched, each for a reason the caller's own
/// gate then reports: a non-integer value being shifted has no width, a
/// non-integer count has no bits to mask, and a vector count of another shape
/// is the mismatch [`super::bit_vector`] refuses.
pub(crate) fn confine(
    ctx: &mut LowerCtx,
    shifted: &HirType,
    count: HirExpr,
    span: Span,
) -> HirExpr {
    let Some(width) = shift_width(shifted) else {
        return count;
    };
    if let HirExprKind::IntLiteral(n) = count.kind {
        if n < 0 || n >= i128::from(width) {
            let shifted_p = ctx.pretty_type(shifted);
            ctx.err(SemanticError::shift_count_too_wide(
                n, width, &shifted_p, span,
            ));
        }
        return count;
    }
    let low_bits = i128::from(width - 1);
    match VectorShape::from_vec_type(&count.ty) {
        // A vector count is masked lane by lane, against a broadcast of the
        // same window.
        Some(shape) if shape.matches_vec(shifted) => {
            let lane = mask_literal(ctx, low_bits, &shape.elem.to_hir_type(), span);
            let mask = splat_lane_scalar(ctx, shape, lane, span);
            and(ctx, count, mask, span)
        }
        Some(_) => count,
        None if count.ty.is_integer() => {
            let mask = mask_literal(ctx, low_bits, &count.ty, span);
            and(ctx, count, mask, span)
        }
        None => count,
    }
}

/// The width a count is confined to: the shifted scalar's, or an integer
/// lane's — a lane shifts by its own count and is bounded by its own width.
fn shift_width(shifted: &HirType) -> Option<u32> {
    match VectorShape::from_vec_type(shifted) {
        Some(shape) => shape.elem.is_integer().then(|| shape.elem.bits()),
        None => shifted.int_bit_width(),
    }
}

/// `low_bits` as a literal of type `ty`.
fn mask_literal(ctx: &mut LowerCtx, low_bits: i128, ty: &HirType, span: Span) -> HirExpr {
    let mut mask = literals::int_literal(ctx, low_bits, span);
    literals::adopt_literal_type(&mut mask, ty);
    mask
}

/// `count & mask`, typed as the count — the mask narrows the count, it does
/// not widen it.
fn and(ctx: &mut LowerCtx, count: HirExpr, mask: HirExpr, span: Span) -> HirExpr {
    let ty = count.ty.clone();
    super::bit::build(ctx, BitOp::And, ty, count, mask, span)
}
