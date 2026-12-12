//! Range inference for HIR expressions, at lowering time.
//!
//! Walks an `HirExpr` and produces an [`IntRange`] describing every value the
//! expression can take at this program point. Conservative: anything it cannot
//! reason about is [`IntRange::unknown`], which every consumer reads as "keep the
//! check".
//!
//! # What this file does and does not decide
//!
//! It decides **which node maps to which operand** — a literal, a local's scope
//! entry, the negation a negative literal parses as, the two operands of a binary.
//! It decides nothing numeric: every bound comes from
//! [`axle_sema_facts::int::transfers`], the same table the two post-lowering
//! evaluators read, over the kernel's saturating `i128` interval domain. Deriving
//! a second arithmetic here would put that second table behind the decision that
//! elides a bounds check, so two properties are structural instead:
//!
//! - **Every wrap is refit through the expression's own type.** The shared table
//!   confines a wrapping operator to [`int_type_range`] of the result type, so with
//!   `x : i8` in `[0, 127]` the range of `x + 100` contains `-29`, the value the
//!   register holds. A bound that excluded it would license eliding a guard the
//!   value needs — which is why the `Cast` arm, an obvious precision win, is safe
//!   by construction.
//! - **A bound never comes out of ⊥.** An empty count range (contradictory
//!   narrowing, `i >= 64 && i < 10`) names a program point that does not execute;
//!   the kernel refuses ⊥ at the source rather than letting an operator read it as
//!   a zero. [`super::check_index_access`] collapses an empty range downstream,
//!   and `nonneg_facts` refuses one on the analysis side for the same reason.
//!
//! Precision: `Or` / `Xor` are bounded by the kernel's all-ones cover rather than a
//! doubled maximum, and `&` by whichever operand is provably non-negative, literal
//! or not.

use axle_hir_core::ops::UnaryOp;
use axle_interval::Interval;

use axle_hir::expr::{HirExpr, HirExprKind};

use axle_sema_facts::int::transfers;
use axle_sema_facts::int::ty_range::{self, int_type_range};

use super::{place_key_of, BoundsScope, IntRange};

/// Infer a static range for `expr` against the current `scope`.
/// Returns [`IntRange::unknown`] for anything it cannot prove.
pub(crate) fn infer_range(expr: &HirExpr, scope: &BoundsScope) -> IntRange {
    IntRange::from_interval(infer_interval(expr, scope))
}

/// The kernel-domain half. Separate from [`infer_range`] so the half-open
/// conversion happens once, at the boundary, instead of at every recursive step —
/// a round trip per node would round a bound off twice per operator.
fn infer_interval(expr: &HirExpr, scope: &BoundsScope) -> Interval {
    // The window the result type can hold. Every operator that can wrap is
    // confined to it by the shared table; a non-integer or unknown width yields
    // `None`, which reads as ⊤ there.
    let self_ty_range = int_type_range(&expr.ty);
    match &expr.kind {
        HirExprKind::IntLiteral(v) => Interval::constant(*v),
        // A parameter reads its range the same way a local does: the scope
        // keys both on a `PlaceKey`, so `while (n > 0)` bounds a parameter's
        // `n % 10` exactly as it bounds a local's.
        HirExprKind::Local(_) | HirExprKind::Param(_) => place_key_of(expr)
            .and_then(|key| scope.range_of(key))
            .map_or_else(Interval::top, |r| r.to_interval()),
        // A negative literal parses as `Unary(Neg, IntLiteral(n))`, so folding it
        // here is what lets `arr[-1]` be flagged at all. Negation wraps at the
        // type's minimum (`-INT_MIN == INT_MIN`), hence the same confinement the
        // wrapping binaries get.
        HirExprKind::Unary(u) if matches!(u.op, UnaryOp::Neg) => {
            let operand = infer_interval(&u.operand, scope);
            ty_range::fit_or_top(operand.neg(), self_ty_range)
        }
        HirExprKind::ArithBinary(ab) => transfers::arith_binary(
            ab.op,
            infer_interval(&ab.lhs, scope),
            infer_interval(&ab.rhs, scope),
            self_ty_range,
        ),
        HirExprKind::BitBinary(bb) => transfers::bit_binary(
            bb,
            infer_interval(&bb.lhs, scope),
            infer_interval(&bb.rhs, scope),
            self_ty_range,
        ),
        _ => Interval::top(),
    }
}

#[cfg(test)]
#[path = "infer_tests.rs"]
mod tests;
