//! How an index expression relates to a loop's induction variable.
//!
//! # Pipeline role
//!
//! The question [`super::random_access`] asks of every indexed read in a loop
//! body — is this access scattered? — is a question about the *index*, and it
//! has exactly three answers. An index that does not move reads one slot; an
//! index affine in the induction variable walks the table in order, which the
//! hardware prefetches and the vectoriser can widen; anything else lands
//! somewhere the previous iteration does not predict, and that is the access
//! whose serial `index → load → store` chain the unroll factor exists to
//! overlap.
//!
//! Asking it as a classification of the whole expression, rather than testing
//! whether the index *is spelled* as a bare non-induction `Local`, is what makes
//! the answer hold for a composed index. `count1[seq[idx]]` and
//! `count2[k]` (`let k = seq[idx] * 4 + seq[idx + 1]`) are the same scatter; only
//! the second happens to bind its index to a local first.
//!
//! # The two directions of the error
//!
//! Neither answer is a correctness matter — the directive is advisory — so the
//! bias is stated rather than derived:
//!
//! - Towards [`IndexClass::Invariant`] for anything unrecognised, which loses a
//!   boost (the direction [`super::random_access`] documents as benign).
//! - A load's value is [`IndexClass::Scattered`] as soon as its own address
//!   moves, because a loaded value carries no arithmetic relation to the
//!   induction variable even when the address is affine — that is precisely the
//!   gather `arr[other[i]]`.
//!
//! One assumption is inherited rather than proven: a non-induction local is
//! taken to move. Proving otherwise needs a loop-invariance analysis this
//! detector does not run, and the assumption is the one the bare-`Local` test
//! already made.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind};

/// What an index expression does across the iterations of one loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexClass {
    /// Reads the same slot every iteration: a literal, a parameter, a field of
    /// something that does not move.
    Invariant,
    /// Walks the table in step with the induction variable — `i`, `i + 1`,
    /// `i * 4`, `i & 63`. Sequential, prefetched, vectorisable: unrolling it
    /// harder buys nothing the back end would not already do.
    Affine,
    /// Neither: the address of iteration `n + 1` is not derivable from the one
    /// at `n`. A gather (`arr[other[i]]`), a hash slot, a value threaded
    /// through another local.
    Scattered,
}

/// Classify `e` used as an index inside a loop whose induction local is
/// `induction`.
pub fn classify(e: &HirExpr, induction: LocalId) -> IndexClass {
    match &e.kind {
        HirExprKind::Local(id) => {
            if *id == induction {
                IndexClass::Affine
            } else {
                IndexClass::Scattered
            }
        }
        // A parameter is not written by the loop's own index arithmetic; a
        // parameter the body *does* assign reads as invariant here, which
        // forfeits a boost rather than inventing one.
        HirExprKind::Param(_) | HirExprKind::SelfExpr | HirExprKind::IntLiteral(_) => {
            IndexClass::Invariant
        }
        // Arithmetic composes: `i * 4 + 1` stays affine, `k + 1` stays
        // scattered. A width cast or a negation changes neither.
        HirExprKind::ArithBinary(b) => {
            join(classify(&b.lhs, induction), classify(&b.rhs, induction))
        }
        HirExprKind::BitBinary(b) => join(classify(&b.lhs, induction), classify(&b.rhs, induction)),
        HirExprKind::Cast(c) => classify(&c.expr, induction),
        HirExprKind::Unary(u) => classify(&u.operand, induction),
        HirExprKind::Ternary(t) => join(
            classify(&t.then_expr, induction),
            classify(&t.else_expr, induction),
        ),
        HirExprKind::NullCoalesce(n) => {
            join(classify(&n.lhs, induction), classify(&n.rhs, induction))
        }
        // The loaded value, not the address: `seq[idx]` is scattered although
        // `idx` is affine, because nothing relates one loaded element to the
        // next.
        HirExprKind::Index(i) => loaded(classify(&i.idx, induction)),
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => {
            loaded(classify(&f.receiver, induction))
        }
        // A call's result moves when what it is given moves. An argument-less
        // call reads as invariant — a missed boost, the benign direction.
        HirExprKind::Call(c) => c
            .args
            .iter()
            .map(|a| classify(a, induction))
            .fold(IndexClass::Invariant, join),
        // Every other shape answers `Invariant`, so an index this module does
        // not model forfeits the boost instead of claiming one.
        _ => IndexClass::Invariant,
    }
}

/// The class of an expression built from two operands of these classes.
/// Scattered dominates affine, which dominates invariant.
fn join(a: IndexClass, b: IndexClass) -> IndexClass {
    match (a, b) {
        (IndexClass::Scattered, _) | (_, IndexClass::Scattered) => IndexClass::Scattered,
        (IndexClass::Affine, _) | (_, IndexClass::Affine) => IndexClass::Affine,
        (IndexClass::Invariant, IndexClass::Invariant) => IndexClass::Invariant,
    }
}

/// The class of a value *loaded* from an address of this class. A load through
/// a moving address yields a value with no relation to the induction variable,
/// affine address or not; a load through a fixed one yields the same value each
/// iteration.
fn loaded(addr: IndexClass) -> IndexClass {
    match addr {
        IndexClass::Invariant => IndexClass::Invariant,
        IndexClass::Affine | IndexClass::Scattered => IndexClass::Scattered,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ops::{ArithOp, BitOp, CastKind};
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::{AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness};

    use axle_hir::expr::{HirArithBinary, HirBitBinary, HirIndexExpr};

    use super::*;

    const IND: LocalId = LocalId(7);

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(id)))
    }

    fn lit(n: i128) -> HirExpr {
        expr(HirExprKind::IntLiteral(n))
    }

    fn add(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        expr(HirExprKind::ArithBinary(HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
            div: Default::default(),
            exactness: Default::default(),
        }))
    }

    fn bit_and(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        expr(HirExprKind::BitBinary(HirBitBinary {
            signedness: Default::default(),
            op: BitOp::And,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        }))
    }

    /// `table[idx]` as an expression — used here as an *index*, which is the
    /// composed form the classification exists for.
    fn read(table: u32, idx: HirExpr) -> HirExpr {
        expr(HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(local(table)),
            idx: Box::new(idx),
            idx_signedness: IndexSignedness::Signed,
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }))
    }

    #[test]
    fn test_classify_induction_local_is_affine() {
        assert_eq!(classify(&local(7), IND), IndexClass::Affine);
    }

    #[test]
    fn test_classify_other_local_is_scattered() {
        assert_eq!(classify(&local(3), IND), IndexClass::Scattered);
    }

    #[test]
    fn test_classify_literal_is_invariant() {
        assert_eq!(classify(&lit(3), IND), IndexClass::Invariant);
    }

    /// `i + 1` walks the table in order — the case a boost must not fire on.
    #[test]
    fn test_classify_induction_plus_constant_is_affine() {
        assert_eq!(classify(&add(local(7), lit(1)), IND), IndexClass::Affine);
    }

    /// `i & 63` wraps but still walks in order.
    #[test]
    fn test_classify_masked_induction_is_affine() {
        assert_eq!(
            classify(&bit_and(local(7), lit(63)), IND),
            IndexClass::Affine
        );
    }

    /// The composed index this classification was written for: `seq[i]` is
    /// affine *as an address* and scattered *as a value*.
    #[test]
    fn test_classify_load_at_affine_address_is_scattered() {
        assert_eq!(classify(&read(1, local(7)), IND), IndexClass::Scattered);
    }

    /// The k-mer shape: `seq[i] * 4 + seq[i + 1]` — arithmetic over two loaded
    /// values stays scattered.
    #[test]
    fn test_classify_arithmetic_over_loads_is_scattered() {
        let composed = add(read(1, local(7)), read(1, add(local(7), lit(1))));
        assert_eq!(classify(&composed, IND), IndexClass::Scattered);
    }

    /// A load through a fixed address is read once, so it does not scatter.
    #[test]
    fn test_classify_load_at_invariant_address_is_invariant() {
        assert_eq!(classify(&read(1, lit(0)), IND), IndexClass::Invariant);
    }

    /// A cast is transparent — `(i as i64)` is the shape every widened index
    /// carries.
    #[test]
    fn test_classify_cast_keeps_the_operand_class() {
        let widened = expr(HirExprKind::Cast(axle_hir::expr::HirCastExpr {
            expr: Box::new(local(7)),
            to: HirType::I64,
            kind: CastKind::IntWidening,
            signedness: ScalarSignedness::Signed,
            narrowing_fit: Default::default(),
        }));
        assert_eq!(classify(&widened, IND), IndexClass::Affine);
    }

    /// A hash slot: `h & self.mask` — one scattered operand carries the whole
    /// expression.
    #[test]
    fn test_classify_scattered_operand_dominates() {
        assert_eq!(
            classify(&bit_and(local(3), lit(63)), IND),
            IndexClass::Scattered
        );
    }

    /// An unmodelled shape forfeits the boost rather than claiming one.
    #[test]
    fn test_classify_unmodelled_shape_is_invariant() {
        assert_eq!(
            classify(&expr(HirExprKind::BoolLiteral(true)), IND),
            IndexClass::Invariant
        );
    }
}
