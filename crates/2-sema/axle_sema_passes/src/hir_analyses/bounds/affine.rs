//! The affine-index shape shared by the bounds passes that recognise one:
//! [`super::relational`]'s difference-bound dataflow and
//! [`super::bounds_redundancy`]'s dominating-offset pass.
//!
//! Both read an index as `base + offset` over some base expression the caller
//! decodes, or as a literal constant. The ceilings a masked or unsigned index
//! carries belong to the relational pass alone: offset dominance compares two
//! accesses' offsets, so it cannot treat a ranged value as a constant.

use axle_hir_core::ops::{ArithOp, BitOp};
use axle_interval::Interval;

use axle_hir::expr::{HirExpr, HirExprKind};

/// The affine shape of an index expression.
pub(crate) enum AffineShape<'a> {
    /// `base + offset` (or `base - k`, as the negated offset). The base is
    /// peeled of widening casts; the caller decides whether its own term model
    /// recognises it.
    Base { base: &'a HirExpr, offset: i128 },
    /// A literal index: its value is the offset.
    FromZero { offset: i128 },
}

/// Recognise `idx`'s affine shape, or `None` for a non-affine arithmetic shape
/// (a product, quotient, remainder, or an unsigned subtraction).
///
/// An unsigned subtraction has no offset form: below zero it wraps to the top
/// of the type, an index the offset form would call negative, so only
/// [`index_ceiling`] is true of it.
pub(crate) fn affine_shape(idx: &HirExpr) -> Option<AffineShape<'_>> {
    let peeled = idx.peel_widening_int_casts();
    if let Some(k) = peeled.as_int_literal() {
        return Some(AffineShape::FromZero { offset: k });
    }
    let HirExprKind::ArithBinary(b) = &peeled.kind else {
        return Some(AffineShape::Base {
            base: peeled,
            offset: 0,
        });
    };
    match b.op {
        ArithOp::Add => add_shape(&b.lhs, &b.rhs),
        // `base - k`; a `- i64::MIN` offset overflows on negation and is dropped.
        ArithOp::Sub => {
            if idx.is_unsigned_integer() || b.lhs.as_int_literal().is_some() {
                return None;
            }
            b.rhs.as_int_literal().and_then(|k: i128| {
                k.checked_neg().map(|offset| AffineShape::Base {
                    base: b.lhs.as_ref(),
                    offset,
                })
            })
        }
        // A product / quotient / remainder is not an affine `base + off`.
        ArithOp::Mul | ArithOp::Div | ArithOp::Mod => None,
    }
}

/// `base + literal` or `literal + base` → the base and the literal. Two literals
/// are a constant, not a base-relative shape, so they answer `None`.
fn add_shape<'a>(lhs: &'a HirExpr, rhs: &'a HirExpr) -> Option<AffineShape<'a>> {
    match (lhs.as_int_literal(), rhs.as_int_literal()) {
        (None, Some(offset)) => Some(AffineShape::Base { base: lhs, offset }),
        (Some(offset), None) => Some(AffineShape::Base { base: rhs, offset }),
        (None, None) | (Some(_), Some(_)) => None,
    }
}

/// The constant ceiling an unsigned or masked index carries whatever value it
/// computes, or `None` when it has none.
pub(crate) fn index_ceiling(idx: &HirExpr) -> Option<i128> {
    mask_ceiling(idx).or_else(|| unsigned_ceiling(idx))
}

/// The largest value an unsigned integer expression of at most
/// [`UNSIGNED_CEILING_MAX_BITS`] bits can take: its type's maximum, whatever it
/// computes. A widening cast around it (`src[i] as i64`) is looked through, as
/// it keeps the value; a narrowing cast is the expression's own type, which
/// already holds the wrapped result. A signed type is refused: it sign-extends
/// to a negative index.
fn unsigned_ceiling(idx: &HirExpr) -> Option<i128> {
    let kind = idx.peel_widening_int_casts().ty.int_kind()?;
    match kind.is_signed() || kind.bits() > UNSIGNED_CEILING_MAX_BITS {
        true => None,
        false => Some(kind.max()),
    }
}

/// The widest unsigned type whose maximum is offered as a ceiling. A wider
/// maximum is never below a length a program can hold, so offering it would
/// only grow the constants the domain carries.
const UNSIGNED_CEILING_MAX_BITS: u32 = 32;

/// The largest value `x & c` can take when one operand is a literal `c`,
/// whatever the other operand is. The bound is the interval kernel's
/// `Interval::and_mask`, and its `lo >= 0` mirror is what refuses a negative
/// mask: a negative literal gives no ceiling.
fn mask_ceiling(idx: &HirExpr) -> Option<i128> {
    let HirExprKind::BitBinary(b) = &idx.peel_widening_int_casts().kind else {
        return None;
    };
    let mask = match b.op {
        BitOp::And => b.rhs.as_int_literal().or_else(|| b.lhs.as_int_literal())?,
        BitOp::Or | BitOp::Xor | BitOp::Shl | BitOp::Shr | BitOp::Ushr => return None,
    };
    match Interval::top().and_mask(mask) {
        Interval::Range { lo, hi } if lo >= 0 => Some(hi),
        Interval::Range { .. } | Interval::Empty => None,
    }
}
