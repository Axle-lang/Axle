//! Range inference for HIR expressions, at lowering time.
//!
//! Walks an `HirExpr` and produces an [`IntRange`] describing every value the
//! expression can take at this program point. Conservative: anything it cannot
//! reason about is [`IntRange::unknown`], which every consumer reads as "keep the
//! check".
//!
//! # What this file does and does not decide
//!
//! It decides **which node maps to which operand** — a literal, a local's
//! scope entry, the negation a negative literal parses as, the two operands of a
//! binary. It decides nothing numeric: every bound comes from
//! [`axle_hir_facts::int::transfers`], the same table the two post-lowering
//! evaluators read, over the kernel's saturating `i128` interval domain.
//!
//! That is not only a tidying. This file carried its own arithmetic — 26 arms
//! over half-open `i64` endpoints with `checked_*` guards — and it was the
//! weakest of the three tables *and* the one driving bounds-check elision. Two
//! properties it did not have, now structural:
//!
//! - **No wrap frontier.** The endpoints were checked against `i64`, never
//!   against the expression's own type, so with `x : i8` in `[0, 127]` the range
//!   of `x + 100` reads `[100, 227]` while the register holds `-29`. Against a
//!   256-slot buffer that range fits `[0, 256)` — the shape of an elision on a
//!   negative index. **Measured, it does not fire**: a narrow-typed index reaches
//!   the elision decision behind the widening cast it wears, and this file's `_`
//!   arm does not descend into a `Cast`, so the range reads unknown and the
//!   guard stays. Coverage, not soundness, is what holds it — which is the
//!   argument. The shared table confines every wrapping operator to
//!   [`int_type_range`] of the result type, so a `Cast` arm — an obvious
//!   precision win — is safe by construction rather than by anyone recalling
//!   why its absence was.
//! - **A bound could come out of ⊥.** An empty count range (contradictory
//!   narrowing, `i >= 64 && i < 10`) lets a hand-written shift arm read a
//!   `checked_shr` failure as a zero and answer `[0, 1)` — "this shift is
//!   exactly zero" — from a //!   program point that does not execute. [`super::check_index_access`] collapses
//!   an empty range downstream, so again nothing fired; the kernel refuses ⊥ at
//!   the source instead, which is what `nonneg_facts` does on the analysis side
//!   for the same reason.
//!
//! Neither is a live miscompile in the hand-written form; both are one edit
//! away from becoming one, which is the whole argument for the shared table.
//!
//! Precision moved with it: `Or` / `Xor` are bounded by the kernel's all-ones
//! cover rather than a doubled maximum, and `&` is bounded by whichever operand
//! is provably non-negative, literal or not.

use axle_hir::{HirExpr, HirExprKind, UnaryOp};

use axle_hir_facts::int::transfers;
use axle_hir_facts::int::ty_range::{self, int_type_range};
use axle_sema_kernel::interval::Interval;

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
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{ArithOp, HirArithBinary, HirNodeId, HirType, LocalId, ScalarSignedness};

    use super::*;
    use crate::hir_builder::bounds::PlaceKey;

    fn lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    #[test]
    fn literal_yields_exact() {
        let s = BoundsScope::new();
        assert_eq!(infer_range(&lit(7), &s), IntRange::exact(7));
    }

    #[test]
    fn local_uses_scope_lookup() {
        let mut s = BoundsScope::new();
        s.bind_place(PlaceKey::Local(3), IntRange::from_range(0, 10));
        let local = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(3)),
        );
        assert_eq!(infer_range(&local, &s), IntRange::from_range(0, 10));
    }

    #[test]
    fn add_propagates_bounds() {
        let s = BoundsScope::new();
        let lhs = lit(2);
        let rhs = lit(3);
        let add = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                exactness: Default::default(),
            }),
        );
        // 2 + 3 = exact 5 → [5, 6[
        assert_eq!(infer_range(&add, &s), IntRange::exact(5));
    }

    #[test]
    fn and_with_constant_mask_bounds_unknown_operand() {
        use axle_hir::{BitOp, HirBitBinary};

        let s = BoundsScope::new();
        // `x & 7` where `x` is an unbound local — provably `[0, 8)`
        // regardless of `x`, since masking by a non-negative constant
        // clears the high bits.
        let x = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(42)),
        );
        let masked = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::BitBinary(HirBitBinary {
                signedness: Default::default(),
                op: BitOp::And,
                lhs: Box::new(x),
                rhs: Box::new(lit(7)),
            }),
        );
        assert_eq!(infer_range(&masked, &s), IntRange::from_range(0, 8));
    }

    /// A contradictory constraint set (`i >= 64 && i < 10`) pins the shift count
    /// to the **empty** half-open range `[64, 64)`, i.e. ⊥ — the program point is
    /// unreachable.
    ///
    /// The answer must be "unknown", and not because of a panic guard. A bound
    /// derived from ⊥ is vacuously true and is a claim about *reachability*, not
    /// about a value; the previous arm turned it into `[0, 1)` — "this shift is
    /// exactly zero" — by shifting an endpoint past the type width and reading the
    /// `checked_shr` failure as a zero. `nonneg_facts` refuses ⊥ for the same
    /// reason on the analysis side, and the kernel refuses it here.
    #[test]
    fn shift_by_an_empty_count_range_is_unknown() {
        use axle_hir::{BitOp, HirBitBinary};

        let mut s = BoundsScope::new();
        s.bind_place(PlaceKey::Local(7), IntRange::from_range(64, 64));
        let count = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(7)),
        );
        let shifted = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::BitBinary(HirBitBinary {
                signedness: Default::default(),
                op: BitOp::Shr,
                lhs: Box::new(lit(100)),
                rhs: Box::new(count),
            }),
        );
        assert_eq!(infer_range(&shifted, &s), IntRange::unknown());
    }

    #[test]
    fn test_neg_of_i64_min_literal_yields_unknown() {
        use axle_hir::HirUnaryExpr;
        // `-(i64::MIN)` is not representable; the Neg fold must degrade
        // to `unknown` rather than overflow on the `checked_neg` step.
        let s = BoundsScope::new();
        let neg = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::Neg,
                operand: Box::new(lit(i128::from(i64::MIN))),
            }),
        );
        assert_eq!(infer_range(&neg, &s), IntRange::unknown());
    }

    #[test]
    fn test_add_at_i64_max_yields_unknown() {
        // `[i64::MAX, ?) + [1, ?)` overflows the upper-bound addition;
        // the arm must bail to `unknown` instead of wrapping. The
        // `exact(i64::MAX)` lhs already has `hi == None`, so the range
        // is one-sided and `both_bounded` short-circuits — assert the
        // safe degradation either way.
        let s = BoundsScope::new();
        let add = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(lit(i128::from(i64::MAX))),
                rhs: Box::new(lit(1)),
                unified_ty: HirType::I64,
                exactness: Default::default(),
            }),
        );
        assert_eq!(infer_range(&add, &s), IntRange::unknown());
    }

    /// A shift whose result cannot be represented degrades to "unknown", which
    /// is what keeps the check. `2^62 << 4` is `2^66`: the previous i64 arm had
    /// to reconstruct the value and test the round trip to notice, because
    /// `checked_shl` truncates rather than failing. In the kernel's `i128`
    /// endpoints the product is exact and simply falls outside the result type's
    /// window, so the confinement answers ⊤ and no arm has to detect anything.
    #[test]
    fn test_shl_beyond_the_result_type_yields_unknown() {
        use axle_hir::BitOp;

        let mut s = BoundsScope::new();
        let big = 1i64 << 62;
        let l = ranged_local(&mut s, 1, IntRange::from_range(0, i128::from(big) + 1));
        let e = bit(BitOp::Shl, l, lit(4));
        assert_eq!(infer_range(&e, &s), IntRange::unknown());
    }

    /// The other side of that frontier: a shift that fits propagates exactly.
    /// `[0, 8] << 2` is `[0, 32]`, i.e. `[0, 33)` half-open.
    #[test]
    fn test_shl_within_the_result_type_propagates() {
        use axle_hir::BitOp;

        let mut s = BoundsScope::new();
        let l = ranged_local(&mut s, 1, IntRange::from_range(0, 9));
        let e = bit(BitOp::Shl, l, lit(2));
        assert_eq!(infer_range(&e, &s), IntRange::from_range(0, 33));
    }

    /// A `BitBinary` node of `i64` result type — wide enough that the wrap
    /// confinement is not what the bit tests are measuring.
    fn bit(op: axle_hir::BitOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::BitBinary(axle_hir::HirBitBinary {
                signedness: Default::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            }),
        )
    }

    /// A local of `i64` type bound to `range` in a fresh scope, plus the node
    /// that reads it — the shape the bit tests need to hand a *range* rather
    /// than a literal to an operand.
    fn ranged_local(s: &mut BoundsScope, id: u32, range: IntRange) -> HirExpr {
        s.bind_place(PlaceKey::Local(id), range);
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                exactness: Default::default(),
            }),
        )
    }

    #[test]
    fn test_apply_arith_sub_propagates_bounds() {
        // `[10, 10] - [1, 1]` = exact 9.
        let s = BoundsScope::new();
        let e = arith(ArithOp::Sub, lit(10), lit(1));
        assert_eq!(infer_range(&e, &s), IntRange::exact(9));
    }

    #[test]
    fn test_apply_arith_mul_propagates_bounds_on_nonneg_operands() {
        // `[3, 3] * [4, 4]` = exact 12.
        let s = BoundsScope::new();
        let e = arith(ArithOp::Mul, lit(3), lit(4));
        assert_eq!(infer_range(&e, &s), IntRange::exact(12));
    }

    /// A mixed-sign product is exact, not unknown. The previous arm required both
    /// operands non-negative and punted otherwise — "mixed signs would require
    /// min/max over the four corner products", which is precisely what
    /// `Interval::mul` does.
    #[test]
    fn test_mul_of_mixed_signs_takes_the_corner_products() {
        let s = BoundsScope::new();
        let e = arith(ArithOp::Mul, lit(-3), lit(4));
        assert_eq!(infer_range(&e, &s), IntRange::exact(-12));
    }

    #[test]
    fn test_apply_arith_div_propagates_bounds_on_nonneg_operands() {
        // `[10, 10] / [2, 2]` = exact 5.
        let s = BoundsScope::new();
        let e = arith(ArithOp::Div, lit(10), lit(2));
        assert_eq!(infer_range(&e, &s), IntRange::exact(5));
    }

    /// A divisor range that *touches* zero still bounds the quotient: dividing by
    /// zero traps, so no value it would have produced is in the result set, and
    /// the surviving values all divided by something in `[1, 2]`. The previous arm
    /// rejected the whole range on the `rlo > 0` guard.
    #[test]
    fn test_div_by_a_range_touching_zero_peels_the_trap() {
        let mut s = BoundsScope::new();
        s.bind_place(PlaceKey::Local(1), IntRange::from_range(0, 3));
        let divisor = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(1)),
        );
        let e = arith(ArithOp::Div, lit(10), divisor);
        assert_eq!(infer_range(&e, &s), IntRange::from_range(5, 11));
    }

    /// `n % 5` on a non-negative `n` lands in `[0, 4]`, i.e. `[0, 5)` half-open.
    /// The previous arm bounded it by the divisor range's *exclusive* upper, one
    /// too wide, because it read the half-open representation as a value.
    #[test]
    fn test_mod_is_bounded_by_the_modulus_minus_one() {
        let s = BoundsScope::new();
        let e = arith(ArithOp::Mod, lit(17), lit(5));
        assert_eq!(infer_range(&e, &s), IntRange::from_range(0, 5));
    }

    /// `[0, 3] | [0, 7]` sets no bit above the top bit of `3 | 7`, so the bound
    /// is `[0, 7]` — `[0, 8)` half-open. The hand-written arm answered
    /// `[0, 16)`: it bounded the result by twice the larger maximum, which is
    /// sound and twice as wide, and the comment said so ("we don't need
    /// bit-width precision here"). The kernel's all-ones cover does.
    #[test]
    fn test_or_is_bounded_by_the_all_ones_cover() {
        use axle_hir::BitOp;

        let mut s = BoundsScope::new();
        let l = ranged_local(&mut s, 1, IntRange::from_range(0, 4));
        let r = ranged_local(&mut s, 2, IntRange::from_range(0, 8));
        let e = bit(BitOp::Or, l, r);
        assert_eq!(infer_range(&e, &s), IntRange::from_range(0, 8));
    }

    #[test]
    fn test_xor_is_bounded_by_the_all_ones_cover() {
        use axle_hir::BitOp;

        let mut s = BoundsScope::new();
        let l = ranged_local(&mut s, 1, IntRange::from_range(0, 4));
        let r = ranged_local(&mut s, 2, IntRange::from_range(0, 8));
        let e = bit(BitOp::Xor, l, r);
        assert_eq!(infer_range(&e, &s), IntRange::from_range(0, 8));
    }

    /// An AND is bounded by whichever operand is provably non-negative, and the
    /// *other* one being negative does not spoil it: masking by `[0, 7]` clears
    /// every bit above bit 2 whatever it is applied to. The hand-written arm
    /// required **both** operands non-negative unless one was a literal, so this
    /// pair answered "unknown" — a conservatism, not a requirement, and the one
    /// that made `arr[i & mask]` depend on how `mask` was spelled.
    #[test]
    fn test_and_is_bounded_by_the_nonneg_operand_alone() {
        use axle_hir::BitOp;

        let mut s = BoundsScope::new();
        let l = ranged_local(&mut s, 1, IntRange::from_range(-4, 4));
        let r = ranged_local(&mut s, 2, IntRange::from_range(0, 8));
        let e = bit(BitOp::And, l, r);
        assert_eq!(infer_range(&e, &s), IntRange::from_range(0, 8));
    }

    #[test]
    fn unknown_lhs_taints_result() {
        let mut s = BoundsScope::new();
        // Local with no recorded range.
        let local = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(99)),
        );
        let add = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(local),
                rhs: Box::new(lit(1)),
                unified_ty: HirType::I32,
                exactness: Default::default(),
            }),
        );
        assert_eq!(infer_range(&add, &s), IntRange::unknown());
        // Sanity: silence unused-mut.
        s.bind_place(PlaceKey::Local(0), IntRange::exact(0));
    }
}
