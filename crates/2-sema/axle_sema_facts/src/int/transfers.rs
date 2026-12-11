//! The one mapping from an Axle integer operator to its kernel interval
//! transfer.
//!
//! # Why it is shared
//!
//! Three places in sema ask what range an integer expression has, and each used
//! to answer with its own table: `axle_sema_passes::hir_analyses::range::eval` (the
//! stamping interpreter), `range::eval_pure` (loop bounds and guard
//! right-hand sides), and `axle_sema_lowering::hir_builder::bounds::infer` (bounds-check
//! elision at lowering time). Three tables for one question, and they did not
//! agree: `Div` answered ⊤ in one and a bound in another, a variable `Mod`
//! divisor bounded the remainder in one and not the next, and the lowering
//! table's `Or`/`Xor` bound was twice as wide as the kernel's for no reason
//! anyone had written down.
//!
//! The disagreements are all *sound* in isolation, which is exactly why nothing
//! reported them: the only symptom is an elision that happens or does not
//! depending on which table was asked.
//!
//! # Why there is no arithmetic here
//!
//! Every arm names a kernel transfer and hands it intervals. It computes no
//! endpoint, tests no literal, and proves nothing about overflow — the kernel's
//! endpoints are `i128` and saturate to ∓∞, so a bound that cannot be
//! represented becomes "unbounded on that side" instead of a wrapped number.
//! A hand-written table has to *detect* that case (`checked_shl` then a
//! round-trip test to see whether bits were lost) and every arm has to remember
//! to; here the hazard has no way to arise.
//!
//! Two consequences worth stating, because they are the domain's to make and
//! not sema's:
//!
//! - **No literal peeking.** `x & mask` is bounded by whichever operand is
//!   provably non-negative, mask or not ([`Interval::bitand`]), and a shift by a
//!   *range* of counts is a transfer of its own ([`Interval::shl_by`] /
//!   [`Interval::shr_by`]). Asking "is this operand a literal?" is a question
//!   about spelling standing in for a question about value.
//! - **One wrap frontier.** The three operators that can wrap (`+ − ×`) and the
//!   left shift are confined to the *result type's* window by
//!   [`fit_or_top`], passed in by the caller. Over-approximating the maths is not
//!   over-approximating the machine: with `x : i8` in `[0, 127]`, the maths
//!   interval of `x + 100` is `[100, 227]`, and the register holds `-29`. A bound
//!   that excludes the value it bounds is not a wider bound — it is a licence to
//!   elide a guard the value needs.

use axle_hir_core::ops::{ArithOp, BitOp, CastKind};
use axle_interval::{IntConversion, Interval, OutOfRange};

use axle_hir::expr::{HirBitBinary, HirCastExpr};

use crate::int::ty_range::fit_or_top;

/// The interval of `l <op> r`, given the operands' intervals and the result
/// type's value window (`None` for a non-integer or unknown width, which
/// [`fit_or_top`] reads as ⊤).
pub fn arith_binary(
    op: ArithOp,
    l: Interval,
    r: Interval,
    self_ty_range: Option<Interval>,
) -> Interval {
    match op {
        // `+ - *` wrap in two's complement, so the maths interval is a sound
        // value bound only when it wholly fits the result type.
        ArithOp::Add => fit_or_top(l.add(r), self_ty_range),
        ArithOp::Sub => fit_or_top(l.sub(r), self_ty_range),
        ArithOp::Mul => fit_or_top(l.mul(r), self_ty_range),
        // `x % d`: the remainder's magnitude is `< |d|` and it follows the
        // dividend's sign, so it fits the operand type and cannot wrap —
        // whether `d` is a literal (the tighter `[0, |d|-1]`) or a variable
        // (`[0, hi_x]`, the fact that unlocks the LCG read loop).
        ArithOp::Mod => l.rem_by(r),
        // `x / d` divides the endpoints when `d` excludes zero, so a quotient is
        // bounded by what it *is* and not merely by its dividend. Confined for
        // the one signed division that does not fit its type: `INT_MIN / -1`.
        ArithOp::Div => fit_or_top(l.div(r), self_ty_range),
    }
}

/// The interval of a bitwise / shift operation. Takes the node because the
/// operator lives on it; the operands arrive already evaluated.
pub fn bit_binary(
    b: &HirBitBinary,
    l: Interval,
    r: Interval,
    self_ty_range: Option<Interval>,
) -> Interval {
    // The language takes a shift count modulo the width of the shifted value, so
    // a count past the width is a smaller one, not a larger shift. Without the
    // width, any count is possible.
    let shift_count = match b.lhs.ty.int_kind() {
        Some(kind) => r.shift_count_in(kind),
        None => Interval::top(),
    };
    match b.op {
        // Bounded by whichever operand is provably non-negative — the mask need
        // not be a constant, and an unknown or negative *other* operand does not
        // spoil the bound.
        BitOp::And => l.bitand(r),
        // An OR or XOR of non-negative operands sets no bit above the top bit of
        // their join; a sign bit on either side spans ⊤.
        BitOp::Or => l.bitor(r),
        BitOp::Xor => l.bitxor(r),
        // `x << k` is a multiply by `2^k`, which wraps: confined to the result
        // type like the other three multiplying operators.
        BitOp::Shl => fit_or_top(l.shl_by(shift_count), self_ty_range),
        // A right shift only shrinks a magnitude, so it needs no confinement.
        // The logical form is the arithmetic one only above zero, and
        // `ushr_by` refuses an operand that is not provably non-negative.
        BitOp::Shr => l.shr_by(shift_count),
        BitOp::Ushr => l.ushr_by(shift_count),
    }
}

/// The interval of a cast, given its operand's interval.
///
/// An integer-to-integer conversion is read at the kinds of the two types, not
/// at the spelling of the cast kind: the machine sign-extends from a signed
/// source, zero-extends from an unsigned one, truncates by keeping the low
/// bits and reinterprets an equal width, so a "widening" of a signed value to
/// an unsigned type moves its negatives to the top of the target. Only a
/// checked narrowing traps on a value the target cannot hold. Every cast that
/// is not between two integer types says nothing about the value.
pub fn int_cast(c: &HirCastExpr, operand: Interval) -> Interval {
    let out_of_range = match c.kind {
        CastKind::CheckedIntNarrowing => OutOfRange::Traps,
        CastKind::IntWidening | CastKind::IntTruncation | CastKind::Reinterpret => {
            OutOfRange::Wraps
        }
        // A saturated value is the operand when it fits, and otherwise one of the
        // target's two bounds: the whole window is the sound answer for the rest.
        CastKind::SaturatingIntNarrowing => {
            return match c.to.int_kind() {
                Some(to) => {
                    let window = Interval::of_kind(to);
                    match operand.le(window) {
                        true => operand,
                        false => window,
                    }
                }
                None => Interval::top(),
            };
        }
        // The result is `T | null`: no integer interval describes it.
        CastKind::FallibleIntNarrowing
        | CastKind::FallibleFloatToInt
        | CastKind::FallibleCodepoint
        | CastKind::IntToFloat
        | CastKind::FloatToInt
        | CastKind::FloatWidening
        | CastKind::FloatTruncation
        | CastKind::Upcast
        | CastKind::Downcast
        | CastKind::EnumToInt
        | CastKind::NullableWrap
        | CastKind::PtrToFn
        | CastKind::NullableUnwrap
        | CastKind::SharedArrayPayload
        | CastKind::SharedPayload => return Interval::top(),
    };
    match (c.expr.ty.int_kind(), c.to.int_kind()) {
        (Some(from), Some(to)) => {
            let converted = operand.converted(IntConversion {
                from,
                to,
                out_of_range,
            });
            // A window check left in the body is refused by the contract check,
            // so what it yields lies inside the window.
            match c.window_check().and_then(|declared| declared.window()) {
                Some(window) => converted.meet(window.interval()),
                None => converted,
            }
        }
        (None, _) | (_, None) => Interval::top(),
    }
}

/// Whether a cast is an integer widening that keeps every value of its
/// operand's type as the same number — `i32 → i64` does, `i32 → u64` does not
/// (a negative source reads as a large unsigned one). The premise a walk that
/// sees through a widening must check before it does.
pub fn cast_keeps_value(c: &HirCastExpr) -> bool {
    let widening = matches!(c.kind, CastKind::IntWidening);
    match (c.expr.ty.int_kind(), c.to.int_kind()) {
        (Some(from), Some(to)) => widening && from.fits_in(to),
        (None, _) | (_, None) => false,
    }
}

#[cfg(test)]
mod cast_tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::{BoundedWindow, HirType, ScalarSignedness};

    use axle_hir::expr::{HirExpr, HirExprKind};

    use super::*;

    fn cast_of(from: HirType, to: HirType, kind: CastKind) -> HirCastExpr {
        HirCastExpr {
            expr: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                from,
                HirExprKind::IntLiteral(0),
            )),
            to,
            kind,
            narrowing_fit: Default::default(),
            signedness: ScalarSignedness::Signed,
        }
    }

    /// A saturated value is the operand when it fits, and otherwise anywhere in
    /// the target's window: the whole window is the answer, never the operand.
    #[test]
    fn test_int_cast_saturating_narrowing_keeps_a_fitting_operand_and_widens_the_rest() {
        let cast = cast_of(HirType::I32, HirType::I8, CastKind::SaturatingIntNarrowing);
        assert_eq!(
            int_cast(&cast, Interval::range(0, 100)),
            Interval::range(0, 100)
        );
        assert_eq!(
            int_cast(&cast, Interval::range(200, 300)),
            Interval::range(-128, 127)
        );
    }

    /// A checked narrowing into a bounded type yields the operand met with the
    /// declared window, not the window itself.
    #[test]
    fn test_int_cast_checked_narrowing_into_a_bounded_type_meets_the_window() {
        let bounded = HirType::bounded(HirType::I32, BoundedWindow { lo: 0, hi: 27 });
        let cast = cast_of(HirType::I64, bounded, CastKind::CheckedIntNarrowing);
        assert_eq!(
            int_cast(&cast, Interval::range(10, 1000)),
            Interval::range(10, 27)
        );
        assert_eq!(
            int_cast(&cast, Interval::range(-5, 5)),
            Interval::range(0, 5)
        );
    }

    /// The same cast into a plain `i32` has no window to meet.
    #[test]
    fn test_int_cast_checked_narrowing_into_a_plain_integer_does_not_meet_a_window() {
        let cast = cast_of(HirType::I64, HirType::I32, CastKind::CheckedIntNarrowing);
        assert_eq!(
            int_cast(&cast, Interval::range(10, 1000)),
            Interval::range(10, 1000)
        );
    }
}

#[cfg(test)]
mod unsigned_tests {
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::int::ty_range::int_type_range;

    /// **The unsigned transfers need no unsigned functions, and this is why.**
    ///
    /// `Interval::div` / `rem_by` / `shr_by` are the *signed* operations. They
    /// are nonetheless correct for unsigned operands, because an unsigned
    /// value's interval is confined to `[0, type_max]` by `fit_or_top`, and
    /// over non-negative inputs signed and unsigned division, remainder and
    /// right shift compute the same thing.
    ///
    /// The premise is what matters: it is the *confinement*, not the type
    /// name. Widen an unsigned interval to ⊤ (which reaches below zero) and
    /// the agreement stops — which is fine, because ⊤ is what a transfer
    /// returns when it cannot say anything.
    #[test]
    fn test_unsigned_operands_are_confined_so_the_signed_transfers_agree() {
        let u32_window = int_type_range(&HirType::U32).expect("u32 has a window");
        assert_eq!(u32_window, Interval::range(0, 4_294_967_295));

        // Division over the whole unsigned range by a positive divisor.
        let big = Interval::range(4_000_000_000, 4_000_000_000);
        let two = Interval::range(2, 2);
        assert_eq!(
            arith_binary(ArithOp::Div, big, two, Some(u32_window)),
            Interval::range(2_000_000_000, 2_000_000_000),
            "an unsigned quotient is the signed one over a non-negative dividend"
        );

        // And the remainder, which the signed `rem_by` bounds by the divisor.
        let seven = Interval::range(7, 7);
        let r = arith_binary(ArithOp::Mod, big, seven, Some(u32_window));
        assert!(
            r.le(Interval::range(0, 6)),
            "an unsigned remainder is in [0, d-1]; got {r:?}"
        );
    }

    /// The other half: a subtraction that could wrap says nothing.
    ///
    /// `[0,10] - [0,10]` is `[-10,10]` in arithmetic and `{0..10} ∪ {2^32-10 ..
    /// 2^32-1}` in a `u32` register. The interval that describes both is ⊤, and
    /// `fit_or_top` produces it because `[-10,10]` does not fit `[0, 2^32-1]`.
    #[test]
    fn test_unsigned_subtraction_that_could_wrap_reports_nothing() {
        let u32_window = int_type_range(&HirType::U32);
        let small = Interval::range(0, 10);
        assert_eq!(
            arith_binary(ArithOp::Sub, small, small, u32_window),
            Interval::top()
        );
        // The same subtraction that cannot go below zero keeps its bound.
        let bigger = Interval::range(20, 30);
        assert_eq!(
            arith_binary(ArithOp::Sub, bigger, small, u32_window),
            Interval::range(10, 30)
        );
    }
}
