//! The one integer value an expression is known to hold, when it is known.
//!
//! A consumer that must act on a *number* — a buffer's element count, a length
//! written into a header — cannot read it off the expression's spelling, and
//! two consumers reading it two ways is the failure this module exists to
//! prevent: a value derived twice can be derived two ways, and the two sit on
//! opposite sides of a memory decision rather than of an optimisation.
//!
//! # Direction of conservatism
//!
//! `None` says the expression is not one known value. It is not "the value is
//! unknown", and it asserts nothing about the number — a consumer that refuses
//! on evidence declines, and a consumer that folds declines. Nothing here ever
//! answers a value the machine would not hold: every computed node is folded
//! through [`super::transfers`], whose endpoint arithmetic the domain confines
//! to the operator's own width — so a product that wraps answers ⊤, never the
//! mathematical value the register does not hold.

use axle_hir::{HirConstValue, HirExpr, HirExprKind, HirGlobal};

use axle_sema_kernel::interval::Interval;

use super::transfers::{arith_binary, bit_binary};
use super::ty_range::int_type_range;

/// The compile-time value of an integer expression, or `None` when the
/// expression does not name exactly one.
///
/// A global is read at its initialiser because `HirLValue` has no `Global`
/// variant: a top-level binding is written once, where it is declared.
///
/// A cast is followed only while it cannot change the value: a consumer
/// compares what it derives against what the machine computes, and a narrowing
/// cast would name a number the destination register never holds.
///
/// A computed node is folded through the interval domain's own transfer rather
/// than evaluated here: `+`, `-`, `*` and `<<` wrap, and `INT_MIN / -1`
/// overflows, so the exact value the register holds is a question the shared
/// transfer already answers for every other consumer of a range. A node whose
/// transfer answers anything wider than one value is refused — bounded is not
/// known.
pub fn const_int(globals: &[HirGlobal], e: &HirExpr) -> Option<i128> {
    match &e.kind {
        HirExprKind::IntLiteral(n) => Some(*n),
        HirExprKind::Global(id) => match globals.get(id.0 as usize)?.init {
            HirConstValue::Int(n) => Some(n),
            _ => None,
        },
        HirExprKind::Cast(c) => {
            let n = const_int(globals, &c.expr)?;
            c.to.int_kind()?.contains(n).then_some(n)
        }
        HirExprKind::ArithBinary(b) => {
            let lhs = Interval::constant(const_int(globals, &b.lhs)?);
            let rhs = Interval::constant(const_int(globals, &b.rhs)?);
            singleton(arith_binary(b.op, lhs, rhs, int_type_range(&e.ty)))
        }
        // `2 * N` reaches the HIR as `N << 1`, so a table sized by a product
        // of a power of two is spelled with this node and not the one above.
        HirExprKind::BitBinary(b) => {
            let lhs = Interval::constant(const_int(globals, &b.lhs)?);
            let rhs = Interval::constant(const_int(globals, &b.rhs)?);
            singleton(bit_binary(b, lhs, rhs, int_type_range(&e.ty)))
        }
        _ => None,
    }
}

/// The one value an interval holds. `⊥` and a range wider than a point both
/// answer `None`.
fn singleton(i: Interval) -> Option<i128> {
    match i {
        Interval::Range { lo, hi } if lo == hi => Some(lo),
        Interval::Range { .. } | Interval::Empty => None,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        ArithOp, CastKind, GlobalId, HirArithBinary, HirCastExpr, HirNodeId, HirType,
        ScalarSignedness,
    };

    use super::*;

    fn lit(ty: HirType, v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::IntLiteral(v),
        )
    }

    fn arith(ty: HirType, op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty.clone(),
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: ty,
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

    /// A computed node is folded through the interval domain's transfer, and a
    /// transfer answers a **bound**: `A * B` in `i16` wraps, so `9·10⁸` does not
    /// fit the operand width and the domain refuses to bound a register that
    /// holds a different number. The fold declines rather than answering the
    /// mathematical product — which is the honest reading of `None`: not one
    /// known value.
    #[test]
    fn test_const_int_product_that_escapes_its_width_declines() {
        let wrapped = arith(
            HirType::I16,
            ArithOp::Mul,
            lit(HirType::I16, 30000),
            lit(HirType::I16, 30000),
        );
        assert_eq!(const_int(&[], &wrapped), None);

        // The same operator inside the width is one value.
        let fits = arith(
            HirType::I16,
            ArithOp::Mul,
            lit(HirType::I16, 100),
            lit(HirType::I16, 300),
        );
        assert_eq!(const_int(&[], &fits), Some(30_000));
    }

    #[test]
    fn test_const_int_cast_that_keeps_the_value_folds_and_a_narrowing_one_declines() {
        let wide = lit(HirType::I64, 4096);
        let to_i32 = cast(wide.clone(), HirType::I32);
        assert_eq!(const_int(&[], &to_i32), Some(4096));

        // 2^40 does not fit an i32, so the cast changes the number and the
        // value the destination holds is not the one the operand named.
        let too_wide = lit(HirType::I64, 1i128 << 40);
        assert_eq!(const_int(&[], &cast(too_wide, HirType::I32)), None);
    }

    /// A node with a runtime input is not a constant, whatever its operator.
    #[test]
    fn test_const_int_non_constant_operand_declines() {
        let local = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(axle_hir::LocalId::new(0)),
        );
        assert_eq!(
            const_int(
                &[],
                &arith(HirType::I32, ArithOp::Add, local, lit(HirType::I32, 1))
            ),
            None
        );
    }

    fn global(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Global(GlobalId::new(id)),
        )
    }
}
