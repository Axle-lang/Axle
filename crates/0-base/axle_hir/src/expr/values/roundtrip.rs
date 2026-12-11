//! The `sext (trunc x)` round trip a narrow index forces, and when it can be
//! dropped from the tree.
//!
//! A bounded accessor takes an `i32` index, so a caller holding an `i64` writes
//! `x as i32`, and the accessor's own body widens it back with `as i64`. When
//! sema proved the truncation keeps its operand's value
//! ([`NarrowingFit::SignedValue`]), the two casts together are the identity on
//! `x`. LLVM does not fold that pair from the `nsw` flag alone: the
//! canonicalisation turns `sext (trunc nsw x)` into a shift pair and forgets the
//! flag, so the pair survives every optimisation level and costs two ALU
//! operations on every address computed through it. Dropping it in the HIR
//! states the identity where it was proven.
//!
//! **Entry**: the witness is stamped on the inner cast. **Exit**: the outer node
//! is the operand, with the operand's own id, span and type.

use std::mem;

use axle_hir_core::ops::CastKind;
use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::ScalarSignedness;
use axle_hir_core::verdict::NarrowingFit;

use crate::expr::{HirExpr, HirExprKind};

/// The operand a proven round trip hands back, and the rule that proved it.
#[derive(Debug)]
pub struct FoldedRoundTrip {
    /// The expression the pair read back unchanged.
    pub operand: HirExpr,
    /// Why the truncation keeps its operand's value.
    pub proven_by: Reason,
}

impl HirExpr {
    /// Take the operand out of `self` when `self` is a sign extension of a
    /// truncation sema proved value-preserving, over an operand of `self`'s own
    /// type.
    ///
    /// Returns `None` and leaves the tree untouched otherwise. On `Some`, the
    /// inner operand's slot holds an `Error` placeholder, so the caller replaces
    /// `self` with [`FoldedRoundTrip::operand`] rather than keeping the shell.
    ///
    /// Only the signed reading is folded: [`NarrowingFit::SignedValue`] claims
    /// `sext (trunc x) == x` and says nothing about `zext`.
    pub fn take_proven_round_trip(&mut self) -> Option<FoldedRoundTrip> {
        let HirExpr { ty, kind, .. } = self;
        let HirExprKind::Cast(outer) = kind else {
            return None;
        };
        if outer.kind != CastKind::IntWidening || outer.signedness != ScalarSignedness::Signed {
            return None;
        }
        let HirExprKind::Cast(inner) = &mut outer.expr.kind else {
            return None;
        };
        if inner.kind != CastKind::IntTruncation
            || inner.narrowing_fit.value != NarrowingFit::SignedValue
            || inner.expr.ty != *ty
        {
            return None;
        }
        let proven_by = inner.narrowing_fit.why;
        let hole = HirExpr::error(inner.expr.id, inner.expr.span, inner.expr.ty.clone());
        Some(FoldedRoundTrip {
            operand: mem::replace(&mut *inner.expr, hole),
            proven_by,
        })
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::stamp::{PassId, Stamped};
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::HirCastExpr;

    const OPERAND_ID: u32 = 7;
    const INNER_ID: u32 = 8;
    const OUTER_ID: u32 = 9;

    fn operand() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(OPERAND_ID),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Local(LocalId::new(0)),
        )
    }

    fn cast(
        id: u32,
        to: HirType,
        kind: CastKind,
        fit: NarrowingFit,
        signedness: ScalarSignedness,
        source: HirExpr,
    ) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            to.clone(),
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(source),
                to,
                kind,
                narrowing_fit: Stamped::new(fit, PassId::Relational, Reason::ContainerWidthBound),
                signedness,
            }),
        )
    }

    fn round_trip(fit: NarrowingFit, signedness: ScalarSignedness) -> HirExpr {
        let truncation = cast(
            INNER_ID,
            HirType::I32,
            CastKind::IntTruncation,
            fit,
            ScalarSignedness::Signed,
            operand(),
        );
        cast(
            OUTER_ID,
            HirType::I64,
            CastKind::IntWidening,
            NarrowingFit::Unknown,
            signedness,
            truncation,
        )
    }

    #[test]
    fn test_take_proven_round_trip_hands_back_the_operand_with_its_own_id() {
        let mut pair = round_trip(NarrowingFit::SignedValue, ScalarSignedness::Signed);
        let folded = pair
            .take_proven_round_trip()
            .expect("a proven signed round trip folds");
        assert_eq!(folded.operand.id, HirNodeId::new(OPERAND_ID));
        assert_eq!(folded.operand.ty, HirType::I64);
        assert_eq!(folded.proven_by, Reason::ContainerWidthBound);
    }

    #[test]
    fn test_take_proven_round_trip_refuses_an_unproven_truncation() {
        let mut pair = round_trip(NarrowingFit::Unknown, ScalarSignedness::Signed);
        assert!(pair.take_proven_round_trip().is_none());
        assert!(
            matches!(&pair.kind, HirExprKind::Cast(outer)
                if matches!(&outer.expr.kind, HirExprKind::Cast(inner)
                    if matches!(inner.expr.kind, HirExprKind::Local(_)))),
            "a refusal must leave the pair intact"
        );
    }

    #[test]
    fn test_take_proven_round_trip_refuses_a_zero_extension() {
        let mut pair = round_trip(NarrowingFit::SignedValue, ScalarSignedness::Unsigned);
        assert!(pair.take_proven_round_trip().is_none());
    }

    #[test]
    fn test_take_proven_round_trip_refuses_a_lone_truncation() {
        let mut lone = cast(
            INNER_ID,
            HirType::I32,
            CastKind::IntTruncation,
            NarrowingFit::SignedValue,
            ScalarSignedness::Signed,
            operand(),
        );
        assert!(lone.take_proven_round_trip().is_none());
    }

    #[test]
    fn test_take_proven_round_trip_refuses_an_operand_of_another_width() {
        let narrower = HirExpr::new(
            HirNodeId::new(OPERAND_ID),
            Span::dummy(),
            HirType::I16,
            HirExprKind::Local(LocalId::new(0)),
        );
        let truncation = cast(
            INNER_ID,
            HirType::I8,
            CastKind::IntTruncation,
            NarrowingFit::SignedValue,
            ScalarSignedness::Signed,
            narrower,
        );
        let mut pair = cast(
            OUTER_ID,
            HirType::I64,
            CastKind::IntWidening,
            NarrowingFit::Unknown,
            ScalarSignedness::Signed,
            truncation,
        );
        assert!(
            pair.take_proven_round_trip().is_none(),
            "`i16 → i8 → i64` is not the identity on the `i16`"
        );
    }
}
