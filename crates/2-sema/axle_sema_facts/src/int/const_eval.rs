//! The one integer value an expression is known to hold, when it is known.
//!
//! A consumer that must act on a *number* — a buffer's element count, a length
//! written into a header — cannot read it off the expression's spelling, and
//! two consumers reading it two ways is the failure this module exists to
//! prevent: a value derived twice can be derived two ways, and the two sit on
//! opposite sides of a memory decision rather than of an optimisation.
//!
//! # Which way it errs
//!
//! `None` says the expression does not hold exactly one value a register can
//! carry. It is not "the value is unknown", and it asserts nothing about the
//! number — a consumer that refuses on evidence declines, and a consumer that
//! folds declines.
//!
//! The value is the machine's, wrap included. Axle emits `add` / `sub` / `mul` /
//! `shl` with neither `nsw` nor `nuw` unless a proof says the flag holds, so a
//! result that leaves the operand's window *is* the wrapped value and not an
//! undefined one, and [`IntKind::wrap`] is that reduction. Answering the arithmetic instead would
//! name a number the register never holds — the same miscompile, one step
//! earlier.
//!
//! The three shapes where the machine has no value at all are declined rather
//! than invented: a division or remainder by zero, a shift count at or past the
//! operand's width, and the one signed quotient that leaves its window
//! (`INT_MIN / -1`, and `INT_MIN % -1` beside it, which shares its guard).
//! Each is faulted or guarded before it executes, so a fold
//! that answered any of them would describe a run that cannot happen.

use axle_common::IntKind;
use axle_hir_core::ops::{ArithOp, BitOp, UnaryOp};
use axle_hir_core::verdict::ArithOverflow;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirConstValue, HirGlobal};

/// The compile-time value of an integer expression, or `None` when the
/// expression does not name exactly one.
///
/// A global is read at its initialiser because `HirLValue` has no `Global`
/// variant: a top-level binding is written once, where it is declared.
pub fn const_int(globals: &[HirGlobal], e: &HirExpr) -> Option<i128> {
    match &e.kind {
        HirExprKind::IntLiteral(n) => Some(*n),
        HirExprKind::Global(id) => match globals.get(id.0 as usize)?.init {
            HirConstValue::Int(n) => Some(n),
            _ => None,
        },
        // An int-to-int cast keeps the storage and re-reads it: narrowing
        // truncates, a same-width signedness flip reinterprets, and widening
        // keeps the value — which is what the destination register holds in
        // all three, so `wrap` answers all three.
        HirExprKind::Cast(c) => {
            let n = const_int(globals, &c.expr)?;
            c.to.int_kind().map(|kind| kind.wrap(n))
        }
        // The operands were converted to the *unified* type, so that is the
        // window the operation wraps in — not the node's own.
        HirExprKind::ArithBinary(b) => {
            // A clamp and a `T | null` have no value this window arithmetic computes.
            if matches!(
                b.exactness.meaning,
                ArithOverflow::Saturating | ArithOverflow::Reported
            ) {
                return None;
            }
            let kind = b.unified_ty.int_kind()?;
            let lhs = const_int(globals, &b.lhs)?;
            let rhs = const_int(globals, &b.rhs)?;
            arith(kind, b.op, lhs, rhs)
        }
        // `2 * N` reaches the HIR as `N << 1`, so a table sized by a product
        // of a power of two is spelled with this node and not the one above.
        HirExprKind::BitBinary(b) => {
            let kind = e.ty.int_kind()?;
            let lhs = const_int(globals, &b.lhs)?;
            let rhs = const_int(globals, &b.rhs)?;
            bit(kind, b.op, lhs, rhs)
        }
        HirExprKind::Unary(u) if matches!(u.op, UnaryOp::Neg) => {
            let n = const_int(globals, &u.operand)?;
            Some(e.ty.int_kind()?.wrap(n.wrapping_neg()))
        }
        _ => None,
    }
}

/// `l <op> r` in `kind`'s window, or `None` where the machine holds no value.
fn arith(kind: IntKind, op: ArithOp, l: i128, r: i128) -> Option<i128> {
    // The wrapping forms, then the reduction: a value that leaves the window is
    // the low bits of the exact result, which is what the instruction leaves in
    // the register at every width — including the `i64` operands whose product
    // does not fit the carrier.
    match op {
        ArithOp::Add => Some(kind.wrap(l.wrapping_add(r))),
        ArithOp::Sub => Some(kind.wrap(l.wrapping_sub(r))),
        ArithOp::Mul => Some(kind.wrap(l.wrapping_mul(r))),
        ArithOp::Div => l.checked_div(r).filter(|_| division_executes(kind, l, r)),
        ArithOp::Mod => l.checked_rem(r).filter(|_| division_executes(kind, l, r)),
    }
}

/// Whether `l / r` and `l % r` run at all in `kind`'s window.
///
/// A zero divisor and the `INT_MIN / -1` shape both abort in the signed guard
/// before the instruction executes, and the guard does not tell `/` from `%`:
/// `INT_MIN % -1` has a mathematical answer, `0`, that no run produces.
fn division_executes(kind: IntKind, l: i128, r: i128) -> bool {
    l.checked_div(r).is_some_and(|q| kind.contains(q))
}

/// `l <op> r` for a bitwise or shift operation. See [`arith`].
fn bit(kind: IntKind, op: BitOp, l: i128, r: i128) -> Option<i128> {
    // A count at or past the width is poison in LLVM, so there is no value to
    // report for either shift.
    let shift = u32::try_from(r).ok().filter(|s| *s < kind.bits());
    match op {
        BitOp::And => Some(kind.wrap(l & r)),
        BitOp::Or => Some(kind.wrap(l | r)),
        BitOp::Xor => Some(kind.wrap(l ^ r)),
        BitOp::Shl => shift.map(|s| kind.wrap(l << s)),
        // The sign bit picks the instruction, so it picks the value: `ashr`
        // shifts the number, `lshr` the bit pattern.
        BitOp::Shr => shift.map(|s| match kind.is_signed() {
            true => l >> s,
            false => pattern(kind, l) >> s,
        }),
        BitOp::Ushr => shift.map(|s| kind.wrap(pattern(kind, l) >> s)),
    }
}

/// `l` as the non-negative number its bit pattern spells in `kind`'s width —
/// what the logical shifts read.
fn pattern(kind: IntKind, l: i128) -> i128 {
    l & ((1i128 << kind.bits()) - 1)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{GlobalId, HirNodeId, LocalId};
    use axle_hir_core::ops::{ArithOp, BitOp, CastKind};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirArithBinary, HirBitBinary, HirCastExpr};

    use super::*;

    fn lit(ty: HirType, v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::IntLiteral(v),
        )
    }

    fn arith_node(ty: HirType, op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty.clone(),
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: Default::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: ty,
                exactness: Default::default(),
            }),
        )
    }

    fn cast(from: HirExpr, to: HirType) -> HirExpr {
        let kind = match &to {
            HirType::I64 => CastKind::IntWidening,
            _ => CastKind::IntTruncation,
        };
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            to.clone(),
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(from),
                to,
                kind,
                narrowing_fit: Default::default(),
                signedness: Default::default(),
            }),
        )
    }

    fn global_int(v: i128) -> HirGlobal {
        HirGlobal {
            id: GlobalId::new(0),
            name: "A".to_string(),
            ty: HirType::I64,
            init: HirConstValue::Int(v),
            span: Span::dummy(),
        }
    }

    fn global(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Global(GlobalId::new(id)),
        )
    }

    #[test]
    fn test_const_int_literal_and_its_negation_fold() {
        // The sign is reattached at lowering, so a negative literal is the
        // literal and not a negation of one.
        assert_eq!(const_int(&[], &lit(HirType::I32, 7)), Some(7));
        assert_eq!(const_int(&[], &lit(HirType::I32, -7)), Some(-7));
    }

    #[test]
    fn test_const_int_global_reads_its_initialiser() {
        assert_eq!(const_int(&[global_int(30000)], &global(0)), Some(30000));
    }

    /// A global the table has no entry for is not a zero, and one whose
    /// initialiser is not an integer has no integer value.
    #[test]
    fn test_const_int_unknown_or_non_integer_global_declines() {
        assert_eq!(const_int(&[], &global(3)), None);
        let mut g = global_int(1);
        g.init = HirConstValue::Bool(true);
        assert_eq!(const_int(&[g], &global(0)), None);
    }

    /// **The wrap is the value.** `30000 * 30000` in `i16` is `-5888` in the
    /// register — `mul i16` with no `nsw` — so a fold that declined here, or
    /// that answered `9·10⁸`, would be describing a different program than the
    /// one that runs.
    #[test]
    fn test_const_int_product_wraps_to_the_value_the_register_holds() {
        let product = arith_node(
            HirType::I16,
            ArithOp::Mul,
            lit(HirType::I16, 30000),
            lit(HirType::I16, 30000),
        );
        let folded = const_int(&[], &product).expect("a product of two literals folds");
        assert_eq!(folded, -5888);
        assert_eq!(folded, i128::from(30000i16.wrapping_mul(30000)));

        // The same operator inside the window is the arithmetic value, so the
        // wrap above is the reduction and not an evaluation policy.
        let fits = arith_node(
            HirType::I16,
            ArithOp::Mul,
            lit(HirType::I16, 100),
            lit(HirType::I16, 300),
        );
        assert_eq!(const_int(&[], &fits), Some(30_000));
    }

    /// The sign bit picks the instruction, and so the value: `>>` on an `i16`
    /// shifts the number, `>>>` the pattern.
    #[test]
    fn test_const_int_arithmetic_and_logical_shift_read_the_sign_bit() {
        let shr = |op: BitOp, v: i128, by: i128| {
            let node = HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I16,
                HirExprKind::BitBinary(HirBitBinary {
                    op,
                    lhs: Box::new(lit(HirType::I16, v)),
                    rhs: Box::new(lit(HirType::I16, by)),
                    signedness: Default::default(),
                }),
            );
            const_int(&[], &node)
        };
        assert_eq!(shr(BitOp::Shr, -4, 1), Some(-2));
        assert_eq!(shr(BitOp::Ushr, -4, 1), Some(32766));
    }

    /// The three shapes the machine has no value for are declined rather than
    /// answered: there is no division by zero, no quotient for `INT_MIN / -1`,
    /// and no shift by the operand's own width.
    #[test]
    fn test_const_int_division_and_shift_that_cannot_execute_decline() {
        assert_eq!(
            const_int(
                &[],
                &arith_node(
                    HirType::I32,
                    ArithOp::Div,
                    lit(HirType::I32, 7),
                    lit(HirType::I32, 0)
                )
            ),
            None
        );
        assert_eq!(
            const_int(
                &[],
                &arith_node(
                    HirType::I16,
                    ArithOp::Div,
                    lit(HirType::I16, -32768),
                    lit(HirType::I16, -1)
                )
            ),
            None
        );
        // `-32768 / 1` is ordinary and folds.
        assert_eq!(
            const_int(
                &[],
                &arith_node(
                    HirType::I16,
                    ArithOp::Div,
                    lit(HirType::I16, -32768),
                    lit(HirType::I16, 1)
                )
            ),
            Some(-32768)
        );
        let shl = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I16,
            HirExprKind::BitBinary(HirBitBinary {
                op: BitOp::Shl,
                lhs: Box::new(lit(HirType::I16, 1)),
                rhs: Box::new(lit(HirType::I16, 16)),
                signedness: Default::default(),
            }),
        );
        assert_eq!(const_int(&[], &shl), None);
    }

    /// `INT_MIN % -1` aborts in the same guard as `INT_MIN / -1`, so its
    /// mathematical `0` is a value no run holds; `-32768 % 3` runs and folds.
    #[test]
    fn test_const_int_remainder_of_int_min_by_minus_one_declines() {
        let rem = |l: i128, r: i128| {
            const_int(
                &[],
                &arith_node(
                    HirType::I16,
                    ArithOp::Mod,
                    lit(HirType::I16, l),
                    lit(HirType::I16, r),
                ),
            )
        };
        assert_eq!(rem(-32768, -1), None);
        assert_eq!(rem(7, 0), None);
        assert_eq!(rem(-32768, 3), Some(-2));
    }

    /// A cast re-reads the same storage, so it folds in both directions: a
    /// widening keeps the value, a narrowing keeps the low bits.
    #[test]
    fn test_const_int_cast_keeps_the_low_bits_in_both_directions() {
        assert_eq!(
            const_int(&[], &cast(lit(HirType::I64, 4096), HirType::I32)),
            Some(4096)
        );
        // 2^40 keeps no more than its low 32 bits in an `i32` register.
        assert_eq!(
            const_int(&[], &cast(lit(HirType::I64, 1i128 << 40), HirType::I32)),
            Some(0)
        );
        assert_eq!(
            const_int(&[], &cast(lit(HirType::I16, -5888), HirType::I64)),
            Some(-5888)
        );
    }

    /// A clamp and a `T | null` have no integer value the window arithmetic
    /// computes, so `checkedAdd` and `saturatingAdd` of two literals decline
    /// where the plain `+` folds.
    #[test]
    fn test_const_int_reported_and_saturating_sums_decline() {
        let sum_with = |meaning| {
            let mut node = arith_node(
                HirType::I32,
                ArithOp::Add,
                lit(HirType::I32, 1),
                lit(HirType::I32, 2),
            );
            if let HirExprKind::ArithBinary(b) = &mut node.kind {
                b.exactness = axle_hir_core::verdict::OverflowSafety::of(meaning);
            }
            const_int(&[], &node)
        };
        assert_eq!(sum_with(ArithOverflow::Exact), Some(3));
        assert_eq!(sum_with(ArithOverflow::Reported), None);
        assert_eq!(sum_with(ArithOverflow::Saturating), None);
    }

    /// A node with a runtime input is not a constant, whatever its operator.
    #[test]
    fn test_const_int_non_constant_operand_declines() {
        let local = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        );
        assert_eq!(
            const_int(
                &[],
                &arith_node(HirType::I32, ArithOp::Add, local, lit(HirType::I32, 1))
            ),
            None
        );
    }
}
