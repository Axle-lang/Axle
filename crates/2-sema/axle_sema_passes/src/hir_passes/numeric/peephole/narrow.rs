//! Width-narrowing folds — the half of the [`super`] catalogue that acts
//! on the *width* a value travels at rather than on its arithmetic.
//!
//! [`fold`] never changes a node's `HirExpr::ty`, so the caller continues
//! into the scalar catalogue with a node of the shape it expected — a
//! narrowed comparison is still a bool-typed `CmpBinary` the reflexive and
//! bool-literal folds may examine in the same visit.

use axle_hir_core::ops::{CastKind, CmpOp};
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_hir::expr::{HirCastExpr, HirCmpBinary, HirExpr, HirExprKind};

/// Collapse a redundant width hop.
///
/// Two shapes, both leaving the node's own type untouched:
///
///   * `(x as N) as M` → `x as M` when both hops truncate — see
///     [`fold_truncation_chain`].
///   * `(a as W) <OP> (b as W)` → `a <OP> b` when the comparison was
///     widened past every operand — see [`fold_widened_comparison`].
pub(super) fn fold(expr: &mut HirExpr) {
    fold_truncation_chain(expr);
    fold_widened_comparison(expr);
}

/// `(x as N) as M` → `x as M`, when **both** hops are truncations.
///
/// A truncation keeps the low bits and discards the rest; it neither
/// consults nor produces a sign. Truncating to `N` and then to `M`
/// therefore keeps the low `M` bits of `x` exactly as truncating straight
/// to `M` does, for every source value and either signedness — the fold is
/// unconditional once both hops are known to narrow.
fn fold_truncation_chain(expr: &mut HirExpr) {
    let HirExprKind::Cast(outer) = &mut expr.kind else {
        return;
    };
    if outer.kind != CastKind::IntTruncation {
        return;
    }
    let Some((source, signedness)) = chained_truncation_source(outer) else {
        return;
    };
    *outer.expr = source;
    // The stamp records the *source* operand's signedness, and the source
    // is now the inner cast's operand, so its witness travels with it.
    outer.set_signedness(signedness);
}

/// The operand a truncation `outer` can address directly, when its own
/// operand is a second truncation.
///
/// The `IntTruncation` label alone is not taken as proof that the pair
/// narrows: the widths are re-read off the types, and **both** hops are
/// checked against them, because the identity being used is
/// `trunc_M(trunc_N(x)) == trunc_M(x)`, which needs the source wider than `N`
/// and `N` at least as wide as `M`. Checking only that the ultimate source is wider than the final
/// target would leave the outer hop unconstrained — a mislabelled widening
/// (`x:i64 as i8 as i32`) satisfies `64 > 32` and is not `x as i32`. The
/// shape the corpus actually contains, `x as i32 as i64`, is refused one
/// step earlier by the outer hop's `IntTruncation` test.
fn chained_truncation_source(outer: &HirCastExpr) -> Option<(HirExpr, ScalarSignedness)> {
    let HirExprKind::Cast(inner) = &outer.expr.kind else {
        return None;
    };
    if inner.kind != CastKind::IntTruncation {
        return None;
    }
    let src_bits = inner.expr.ty.int_bit_width()?;
    let mid_bits = inner.to.int_bit_width()?;
    let dst_bits = outer.to.int_bit_width()?;
    if src_bits <= mid_bits || mid_bits < dst_bits {
        return None;
    }
    Some(((*inner.expr).clone(), inner.signedness))
}

/// `(a as W) <OP> (b as W)` → `a <OP> b`, dropping a widening the
/// comparison never needed.
///
/// **The legality condition, in full.** The rewrite fires only when all of
/// the following hold; each one is a way the narrowed comparison could
/// otherwise answer differently from the wide one.
///
/// 1. The comparison's stamped `unified_ty` is an integer type — the width
///    the operands were promoted to.
/// 2. **Every** operand is either an `IntWidening` cast whose target is
///    exactly that `unified_ty`, or an integer literal. One operand that is
///    neither — a value born wide, such as an `i64` field — sinks the fold:
///    narrowing would compare against a truncation of a value that has no
///    reason to fit. `ArrayList`'s `index as i64 >= self.size` guard is
///    exactly that case, and it must be refused.
/// 3. At least one operand is a cast; two literals are `const_fold`'s
///    business, not ours.
/// 4. Every cast operand widens from the **same** narrow type, so a single
///    narrow width exists to compare at.
/// 5. Every cast operand carries the **same** extension. This is what
///    preserves `==` / `!=`: each extension is injective on its own,
///    but `sext` and `zext` are not injective *together* — `sext(i8 -1)` is
///    `-1` and `zext(i8 0xFF)` is `255`, two distinct wide values for one
///    narrow bit pattern, so a mixed pair that compares unequal wide
///    compares equal narrow.
/// 6. For an **ordered** predicate, that extension also equals the
///    signedness of the type the comparison reads at. `sext` preserves the
///    *signed* order and `zext` the *unsigned* one, so an `slt` over two zero
///    extensions is
///    really an unsigned narrow comparison; re-emitting it as a signed
///    narrow `slt` would flip the answer for every operand whose narrow
///    sign bit is set. Equality imposes nothing here — it does not order
///    its operands, so it reads the same under either witness.
/// 7. Every literal is exactly representable in the narrow type under that
///    witness — see [`literal_fits`]. A literal outside the narrow range
///    makes the wide comparison constant; leaving it wide keeps that
///    answer, whereas truncating it would invent a narrow value something
///    can equal.
///
/// Under those seven, each operand's wide value is the image of its narrow
/// value under one common injective extension that preserves the order the
/// predicate reads, so the predicate answers identically at either width.
///
/// The SwissTable control-byte test is the shape this exists for:
/// `meta[slot] as i32 != -128` on an `i8` byte, run once per probe,
/// becomes `meta[slot] != -128` at `i8` and the `sext` disappears.
///
/// **Both signednesses are read off the types, never off the stamps.** This
/// fold runs before `scalar_signedness` has written the casts' and the
/// comparison's witnesses, so the stamps still hold the builder's default
/// (`Signed`). An extension is a property of its source type and an order of
/// the type compared at, and both types are final here: reading the stamps
/// instead took a `u8` widened to `i32` for a sign extension and folded
/// `(x as i32) < -1` into the always-true `x < 255`.
fn fold_widened_comparison(expr: &mut HirExpr) {
    let HirExprKind::CmpBinary(cb) = &expr.kind else {
        return;
    };
    let Some(wide_bits) = cb.unified_ty.int_bit_width() else {
        return;
    };
    let (Some(lhs), Some(rhs)) = (
        narrow_view(&cb.lhs, &cb.unified_ty),
        narrow_view(&cb.rhs, &cb.unified_ty),
    ) else {
        return;
    };
    let Some((narrow_ty, extension)) = common_narrow_source(&lhs, &rhs) else {
        return;
    };
    let compared_as = cb.unified_ty.scalar_signedness();
    if is_ordered(cb.op) && extension != compared_as {
        return;
    }
    let Some(narrow_bits) = narrow_ty.int_bit_width() else {
        return;
    };
    let fits = |side: &NarrowView<'_>| side.fits_in(narrow_bits, wide_bits, extension);
    if !(fits(&lhs) && fits(&rhs)) {
        return;
    }
    let narrowed = HirCmpBinary {
        // `scalar_signedness` restamps this from `unified_ty` when it runs;
        // stating the narrow type's answer keeps the node true until then.
        signedness: narrow_ty.scalar_signedness(),
        op: cb.op,
        lhs: Box::new(lhs.into_narrow(narrow_ty.clone())),
        rhs: Box::new(rhs.into_narrow(narrow_ty.clone())),
        unified_ty: narrow_ty,
    };
    expr.kind = HirExprKind::CmpBinary(narrowed);
}

/// One comparison operand, seen through the widening the promotion added.
enum NarrowView<'a> {
    /// An `IntWidening` cast to the comparison type: the operand really
    /// lives at `source.ty`, and `extension` is how it was widened — the
    /// signedness of `source.ty`, which is what decides `sext` or `zext`.
    Widened {
        source: &'a HirExpr,
        extension: ScalarSignedness,
    },
    /// An integer literal, carried with its node so the rewrite keeps the
    /// original id and span and only restates the type.
    Literal { node: &'a HirExpr, value: i128 },
}

impl NarrowView<'_> {
    /// Whether this operand survives the move to `narrow_bits`. A widened
    /// operand does by construction — that width is where it came from. A
    /// literal must be reachable by the extension.
    fn fits_in(&self, narrow_bits: u32, wide_bits: u32, extension: ScalarSignedness) -> bool {
        match self {
            NarrowView::Widened { .. } => true,
            NarrowView::Literal { value, .. } => {
                literal_fits(*value, narrow_bits, wide_bits, extension)
            }
        }
    }

    /// The operand as it reads at `narrow_ty` — the widening's source, or
    /// the literal re-typed. Both are clones: the HIR is a tree, so the
    /// rewritten comparison owns its operands.
    fn into_narrow(self, narrow_ty: HirType) -> HirExpr {
        match self {
            NarrowView::Widened { source, .. } => source.clone(),
            NarrowView::Literal { node, .. } => {
                let mut lit = node.clone();
                lit.ty = narrow_ty;
                lit
            }
        }
    }
}

/// Classify one comparison operand. `Some` only for an integer literal, or
/// an `IntWidening` cast that reaches exactly `unified_ty` from an integer
/// source; anything else is a value the comparison genuinely needs at the
/// wide type.
fn narrow_view<'a>(operand: &'a HirExpr, unified_ty: &HirType) -> Option<NarrowView<'a>> {
    if let HirExprKind::IntLiteral(value) = operand.kind {
        return Some(NarrowView::Literal {
            node: operand,
            value,
        });
    }
    let HirExprKind::Cast(cast) = &operand.kind else {
        return None;
    };
    if cast.kind != CastKind::IntWidening || &cast.to != unified_ty {
        return None;
    }
    // A non-integer source (`bool`, `char`, an enum) has no narrow integer
    // width to compare at, whatever the cast is labelled.
    cast.expr.ty.int_bit_width()?;
    Some(NarrowView::Widened {
        source: &cast.expr,
        extension: cast.expr.ty.scalar_signedness(),
    })
}

/// The narrow type and extension the two operands agree on; `None` when
/// they disagree, or when neither is a cast and there is nothing to narrow.
fn common_narrow_source(
    lhs: &NarrowView<'_>,
    rhs: &NarrowView<'_>,
) -> Option<(HirType, ScalarSignedness)> {
    let widened = |side: &NarrowView<'_>| match side {
        NarrowView::Widened { source, extension } => Some((source.ty.clone(), *extension)),
        NarrowView::Literal { .. } => None,
    };
    match (widened(lhs), widened(rhs)) {
        (Some(l), Some(r)) => (l == r).then_some(l),
        (Some(only), None) | (None, Some(only)) => Some(only),
        (None, None) => None,
    }
}

/// Whether the wide literal `value` is the image of some narrow value under
/// a `narrow_bits` → `wide_bits` extension of the given signedness — the
/// condition for re-typing the literal to the narrow type without changing
/// what it compares equal to.
///
/// Signed: the value must sit inside the narrow signed range, because
/// `sext` reaches exactly `[-2^(n-1), 2^(n-1) - 1]`. Unsigned: the value's
/// bit pattern *at the wide width* must fit in `narrow_bits`, because
/// `zext` reaches exactly `[0, 2^n - 1]`.
fn literal_fits(
    value: i128,
    narrow_bits: u32,
    wide_bits: u32,
    extension: ScalarSignedness,
) -> bool {
    // A narrow width is strictly below a wide one and the widest Axle
    // integer is 64 bits, so `narrow_bits` is at most 32 and neither shift
    // below can reach the width of the type it shifts.
    match extension {
        ScalarSignedness::Signed => {
            let bound = 1i128 << (narrow_bits - 1);
            (-bound..bound).contains(&value)
        }
        ScalarSignedness::Unsigned => {
            let wide_mask = if wide_bits >= 64 {
                u64::MAX
            } else {
                (1u64 << wide_bits) - 1
            };
            ((value as u64) & wide_mask) < (1u64 << narrow_bits)
        }
    }
}

/// Whether `op` orders its operands, and so reads differently under a
/// signed and an unsigned extension. Equality does not.
fn is_ordered(op: CmpOp) -> bool {
    match op {
        CmpOp::Eq | CmpOp::NotEq => false,
        CmpOp::Less | CmpOp::LessEq | CmpOp::Greater | CmpOp::GreaterEq => true,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};

    use super::*;

    fn local(ty: HirType, slot: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Local(LocalId::new(slot)),
        )
    }

    fn lit(ty: HirType, value: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::IntLiteral(value),
        )
    }

    fn cast(kind: CastKind, to: HirType, operand: HirExpr) -> HirExpr {
        cast_extended(kind, to, operand, ScalarSignedness::Signed)
    }

    fn cast_extended(
        kind: CastKind,
        to: HirType,
        operand: HirExpr,
        signedness: ScalarSignedness,
    ) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            to.clone(),
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(operand),
                to,
                kind,
                signedness,
                narrowing_fit: Default::default(),
            }),
        )
    }

    fn cmp(op: CmpOp, lhs: HirExpr, rhs: HirExpr, unified_ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                signedness: ScalarSignedness::Signed,
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty,
            }),
        )
    }

    fn cast_of(expr: &HirExpr) -> Option<&HirCastExpr> {
        match &expr.kind {
            HirExprKind::Cast(c) => Some(c),
            _ => None,
        }
    }

    fn cmp_of(expr: &HirExpr) -> Option<&HirCmpBinary> {
        match &expr.kind {
            HirExprKind::CmpBinary(c) => Some(c),
            _ => None,
        }
    }

    // ---- the truncation chain -------------------------------------------

    #[test]
    fn test_fold_truncation_chain_collapses_to_one_cast() {
        // `(x as i32) as i8` on an `i64` source — the SwissTable h2 tag.
        let inner = cast(
            CastKind::IntTruncation,
            HirType::I32,
            local(HirType::I64, 0),
        );
        let mut e = cast(CastKind::IntTruncation, HirType::I8, inner);
        fold(&mut e);
        let c = cast_of(&e).expect("the node stays a cast");
        assert_eq!(c.to, HirType::I8, "the final width is untouched");
        assert!(
            matches!(c.expr.kind, HirExprKind::Local(_)),
            "the intermediate cast is gone: {:?}",
            c.expr.kind
        );
        assert_eq!(e.ty, HirType::I8);
    }

    /// The chain's source witness travels with the source it describes.
    #[test]
    fn test_fold_truncation_chain_adopts_the_inner_signedness() {
        let inner = cast_extended(
            CastKind::IntTruncation,
            HirType::I32,
            local(HirType::I64, 0),
            ScalarSignedness::Unsigned,
        );
        let mut e = cast(CastKind::IntTruncation, HirType::I8, inner);
        fold(&mut e);
        let c = cast_of(&e).expect("the node stays a cast");
        assert_eq!(c.signedness, ScalarSignedness::Unsigned);
    }

    /// `x as i32 as i64` — a truncation under a *widening*. The pair keeps
    /// only the low 32 bits of an `i64`, which `x as i64` does not; the
    /// corpus contains exactly this shape (`dijkstra_heap`'s index casts)
    /// and it must survive untouched.
    #[test]
    fn test_fold_truncation_chain_refuses_a_widening_outer_hop() {
        let inner = cast(
            CastKind::IntTruncation,
            HirType::I32,
            local(HirType::I64, 0),
        );
        let mut e = cast(CastKind::IntWidening, HirType::I64, inner);
        fold(&mut e);
        let c = cast_of(&e).expect("the node stays a cast");
        assert!(
            matches!(c.expr.kind, HirExprKind::Cast(_)),
            "the inner truncation must survive: {:?}",
            c.expr.kind
        );
    }

    /// A widening *under* a truncation is not a chain of truncations
    /// either: the intermediate is where the sign extension happened, so
    /// the pair is left to the widths that describe it.
    #[test]
    fn test_fold_truncation_chain_refuses_a_widening_inner_hop() {
        let inner = cast(CastKind::IntWidening, HirType::I64, local(HirType::I8, 0));
        let mut e = cast(CastKind::IntTruncation, HirType::I8, inner);
        fold(&mut e);
        let c = cast_of(&e).expect("the node stays a cast");
        assert!(matches!(c.expr.kind, HirExprKind::Cast(_)));
    }

    /// A lone truncation has nothing to chain with.
    #[test]
    fn test_fold_truncation_chain_leaves_a_single_cast_alone() {
        let mut e = cast(CastKind::IntTruncation, HirType::I8, local(HirType::I64, 0));
        fold(&mut e);
        let c = cast_of(&e).expect("the node stays a cast");
        assert!(matches!(c.expr.kind, HirExprKind::Local(_)));
    }

    // ---- the widened comparison ------------------------------------------

    #[test]
    fn test_fold_widened_comparison_narrows_against_a_fitting_literal() {
        // `meta[slot] as i32 != -128` — the SwissTable control-byte test.
        let widened = cast(CastKind::IntWidening, HirType::I32, local(HirType::I8, 0));
        let mut e = cmp(CmpOp::NotEq, widened, lit(HirType::I32, -128), HirType::I32);
        fold(&mut e);
        let c = cmp_of(&e).expect("the node stays a comparison");
        assert_eq!(c.unified_ty, HirType::I8, "the compare moves to i8");
        assert!(
            matches!(c.lhs.kind, HirExprKind::Local(_)),
            "the sext is gone: {:?}",
            c.lhs.kind
        );
        assert_eq!(c.lhs.ty, HirType::I8);
        assert!(matches!(c.rhs.kind, HirExprKind::IntLiteral(-128)));
        assert_eq!(c.rhs.ty, HirType::I8, "the literal is re-typed, not cast");
        assert_eq!(e.ty, HirType::Bool);
    }

    /// An ordered predicate narrows too when the extension agrees with it:
    /// `sext` preserves the signed order, so `metaByte as i32 >= 0` is
    /// `metaByte >= 0` at `i8`.
    #[test]
    fn test_fold_widened_comparison_narrows_a_signed_ordered_predicate() {
        let widened = cast(CastKind::IntWidening, HirType::I32, local(HirType::I8, 0));
        let mut e = cmp(
            CmpOp::GreaterEq,
            widened,
            lit(HirType::I32, 0),
            HirType::I32,
        );
        fold(&mut e);
        let c = cmp_of(&e).expect("the node stays a comparison");
        assert_eq!(c.unified_ty, HirType::I8);
        assert!(matches!(c.lhs.kind, HirExprKind::Local(_)));
    }

    /// Both sides widened from the same narrow type: the widening is pure
    /// promotion overhead and both drop.
    #[test]
    fn test_fold_widened_comparison_narrows_two_matching_casts() {
        let l = cast(CastKind::IntWidening, HirType::I32, local(HirType::I8, 0));
        let r = cast(CastKind::IntWidening, HirType::I32, local(HirType::I8, 1));
        let mut e = cmp(CmpOp::Eq, l, r, HirType::I32);
        fold(&mut e);
        let c = cmp_of(&e).expect("the node stays a comparison");
        assert_eq!(c.unified_ty, HirType::I8);
        assert!(matches!(c.lhs.kind, HirExprKind::Local(_)));
        assert!(matches!(c.rhs.kind, HirExprKind::Local(_)));
    }

    /// **The refusal the fold exists to get right.** `index as i64 >=
    /// self.size` (`ArrayList`'s bounds guard): the right side is born
    /// `i64` and can exceed `i32::MAX`, so narrowing to `i32` would compare
    /// the index against a truncation of the size and admit an
    /// out-of-range index. One non-narrowable operand sinks the fold.
    #[test]
    fn test_fold_widened_comparison_refuses_a_natively_wide_operand() {
        let widened = cast(CastKind::IntWidening, HirType::I64, local(HirType::I32, 0));
        let mut e = cmp(
            CmpOp::GreaterEq,
            widened,
            local(HirType::I64, 1),
            HirType::I64,
        );
        fold(&mut e);
        let c = cmp_of(&e).expect("the node stays a comparison");
        assert_eq!(c.unified_ty, HirType::I64, "the compare stays at i64");
        assert!(
            matches!(c.lhs.kind, HirExprKind::Cast(_)),
            "the widening must survive: {:?}",
            c.lhs.kind
        );
    }

    /// A literal outside the narrow range would have to be truncated to
    /// fit, and `-129` truncated to `i8` is `127` — a value the byte can
    /// equal. The wide comparison is constantly true; the narrow one is
    /// not. Refused.
    #[test]
    fn test_fold_widened_comparison_refuses_an_out_of_range_literal() {
        let widened = cast(CastKind::IntWidening, HirType::I32, local(HirType::I8, 0));
        let mut e = cmp(CmpOp::NotEq, widened, lit(HirType::I32, -129), HirType::I32);
        fold(&mut e);
        let c = cmp_of(&e).expect("the node stays a comparison");
        assert_eq!(c.unified_ty, HirType::I32);
        assert!(matches!(c.lhs.kind, HirExprKind::Cast(_)));
    }

    /// Two operands widened from *different* narrow types have no common
    /// width to compare at.
    #[test]
    fn test_fold_widened_comparison_refuses_mismatched_narrow_types() {
        let l = cast(CastKind::IntWidening, HirType::I32, local(HirType::I8, 0));
        let r = cast(CastKind::IntWidening, HirType::I32, local(HirType::I16, 1));
        let mut e = cmp(CmpOp::Less, l, r, HirType::I32);
        fold(&mut e);
        let c = cmp_of(&e).expect("the node stays a comparison");
        assert_eq!(c.unified_ty, HirType::I32);
    }

    /// **The other refusal that carries the fold.** A zero-extended operand
    /// under a signed ordered predicate: `slt` over a `zext` is an
    /// *unsigned* narrow comparison, so re-emitting it as a signed narrow
    /// `slt` would flip the answer for every byte with the high bit set.
    /// The witnesses disagree, so the widening stays.
    #[test]
    fn test_fold_widened_comparison_refuses_an_ordered_signedness_mismatch() {
        let widened = cast(CastKind::IntWidening, HirType::I32, local(HirType::U8, 0));
        let mut e = cmp(CmpOp::Less, widened, lit(HirType::I32, 5), HirType::I32);
        fold(&mut e);
        let c = cmp_of(&e).expect("the node stays a comparison");
        assert_eq!(c.unified_ty, HirType::I32);
        assert!(matches!(c.lhs.kind, HirExprKind::Cast(_)));
    }

    /// The same disagreement is harmless for equality, which does not order
    /// its operands: `zext(x) == 5` and `x == 5` at `u8` agree, because a
    /// zero extension is injective and `5` is reachable through it.
    #[test]
    fn test_fold_widened_comparison_narrows_equality_despite_the_witness() {
        let widened = cast(CastKind::IntWidening, HirType::I32, local(HirType::U8, 0));
        let mut e = cmp(CmpOp::Eq, widened, lit(HirType::I32, 5), HirType::I32);
        fold(&mut e);
        let c = cmp_of(&e).expect("the node stays a comparison");
        assert_eq!(
            c.unified_ty,
            HirType::U8,
            "the compare moves to the source type"
        );
        assert!(matches!(c.lhs.kind, HirExprKind::Local(_)));
    }

    /// Two *differently* extended operands break equality itself: one `i8`
    /// bit pattern reaches two wide values, so the narrow compare would say
    /// equal where the wide one says otherwise.
    #[test]
    fn test_fold_widened_comparison_refuses_mixed_extensions() {
        let l = cast(CastKind::IntWidening, HirType::I32, local(HirType::I8, 0));
        let r = cast(CastKind::IntWidening, HirType::I32, local(HirType::U8, 1));
        let mut e = cmp(CmpOp::Eq, l, r, HirType::I32);
        fold(&mut e);
        let c = cmp_of(&e).expect("the node stays a comparison");
        assert_eq!(c.unified_ty, HirType::I32);
        assert!(matches!(c.lhs.kind, HirExprKind::Cast(_)));
    }

    /// The miscompile the type-read extension closes: the builder stamps every
    /// cast `Signed` before `scalar_signedness` runs, so a `u8` widened to `i32`
    /// looked sign-extended and `(x as i32) < -1` became the always-true
    /// `x < 255` at `u8`. The source type says `zext`, which disagrees with the
    /// signed order, and the fold must refuse whatever the stamp holds.
    #[test]
    fn test_fold_widened_comparison_reads_the_extension_off_the_source_type() {
        let stamped_signed = cast_extended(
            CastKind::IntWidening,
            HirType::I32,
            local(HirType::U8, 0),
            ScalarSignedness::Signed,
        );
        let mut e = cmp(
            CmpOp::Less,
            stamped_signed,
            lit(HirType::I32, -1),
            HirType::I32,
        );
        fold(&mut e);
        let c = cmp_of(&e).expect("the node stays a comparison");
        assert_eq!(c.unified_ty, HirType::I32, "the compare stays at i32");
        assert!(matches!(c.lhs.kind, HirExprKind::Cast(_)));
    }

    /// Two literals carry no widening; folding them is `const_fold`'s job.
    #[test]
    fn test_fold_widened_comparison_refuses_two_literals() {
        let mut e = cmp(
            CmpOp::Eq,
            lit(HirType::I32, 1),
            lit(HirType::I32, 2),
            HirType::I32,
        );
        fold(&mut e);
        let c = cmp_of(&e).expect("the node stays a comparison");
        assert_eq!(c.unified_ty, HirType::I32);
    }

    /// A float comparison has no integer width to narrow to.
    #[test]
    fn test_fold_widened_comparison_refuses_float_operands() {
        let mut e = cmp(
            CmpOp::Less,
            local(HirType::F64, 0),
            local(HirType::F64, 1),
            HirType::F64,
        );
        fold(&mut e);
        let c = cmp_of(&e).expect("the node stays a comparison");
        assert_eq!(c.unified_ty, HirType::F64);
    }

    // ---- the representability rule, on its own ---------------------------

    #[test]
    fn test_literal_fits_signed_range_is_inclusive_at_both_ends() {
        for (value, expected) in [(-128, true), (127, true), (-129, false), (128, false)] {
            assert_eq!(
                literal_fits(value, 8, 32, ScalarSignedness::Signed),
                expected,
                "i8 signed range check for {value}"
            );
        }
    }

    #[test]
    fn test_literal_fits_unsigned_reads_the_wide_bit_pattern() {
        // `-1` at i32 is `0xFFFFFFFF`, which no 8-bit zero extension reaches.
        assert!(!literal_fits(-1, 8, 32, ScalarSignedness::Unsigned));
        assert!(literal_fits(255, 8, 32, ScalarSignedness::Unsigned));
        assert!(!literal_fits(256, 8, 32, ScalarSignedness::Unsigned));
    }

    #[test]
    fn test_is_ordered_splits_equality_from_the_order_predicates() {
        assert!(!is_ordered(CmpOp::Eq));
        assert!(!is_ordered(CmpOp::NotEq));
        for op in [CmpOp::Less, CmpOp::LessEq, CmpOp::Greater, CmpOp::GreaterEq] {
            assert!(is_ordered(op), "{op:?} orders its operands");
        }
    }
}
