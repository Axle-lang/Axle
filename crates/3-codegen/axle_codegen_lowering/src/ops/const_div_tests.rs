//! Unit tests of the `const_div` module.

use axle_codegen_llvm_kernel::ir::Context;

use super::*;

/// An ordinary constant operand, away from every boundary.
const ORDINARY: i64 = 5;
/// A constant divisor that is neither `0` nor `-1`.
const POSITIVE_DIVISOR: i64 = 2;
/// The signed divisor that makes `INT_MIN / d` unrepresentable.
const MINUS_ONE: i64 = -1;
/// The widths a division operand can have, with the minimum each holds.
const MINIMA: [(IntBits, i64); 4] = [
    (IntBits::B8, i8::MIN as i64),
    (IntBits::B16, i16::MIN as i64),
    (IntBits::B32, i32::MIN as i64),
    (IntBits::B64, i64::MIN),
];

/// A constant of `bits` width whose sign-extended reading is `value`.
fn constant(context: &Context, bits: IntBits, value: i64) -> Int<'_> {
    context
        .types()
        .int(bits)
        .const_bits(value as u64, SignFill::SignExtended)
}

#[test]
fn test_signed_div_safe_zero_divisor_is_never_safe() {
    let context = Context::new();
    let zero = constant(&context, IntBits::B32, 0);
    let dividend = constant(&context, IntBits::B32, ORDINARY);
    assert!(!is_const_signed_div_safe(dividend, zero));
    let minimum = constant(&context, IntBits::B32, i64::from(i32::MIN));
    assert!(!is_const_signed_div_safe(minimum, zero));
}

/// A divisor other than `0` and `-1` rules both faults out whatever the
/// dividend is, `INT_MIN` included.
#[test]
fn test_signed_div_safe_ordinary_divisor_is_safe_for_any_dividend() {
    let context = Context::new();
    let divisor = constant(&context, IntBits::B32, POSITIVE_DIVISOR);
    let minimum = constant(&context, IntBits::B32, i64::from(i32::MIN));
    assert!(is_const_signed_div_safe(minimum, divisor));
}

/// `INT_MIN / -1` is the one unrepresentable quotient, at every width.
#[test]
fn test_signed_div_safe_minus_one_over_the_minimum_is_unsafe_at_every_width() {
    let context = Context::new();
    for (bits, minimum) in MINIMA {
        let divisor = constant(&context, bits, MINUS_ONE);
        let at_minimum = constant(&context, bits, minimum);
        assert!(
            !is_const_signed_div_safe(at_minimum, divisor),
            "INT_MIN / -1 must stay guarded at {bits:?}"
        );
    }
}

/// One above the minimum is representable when negated, so the guard may
/// go; the boundary is exact.
#[test]
fn test_signed_div_safe_minus_one_over_one_above_the_minimum_is_safe() {
    let context = Context::new();
    for (bits, minimum) in MINIMA {
        let divisor = constant(&context, bits, MINUS_ONE);
        let above_minimum = constant(&context, bits, minimum + 1);
        assert!(
            is_const_signed_div_safe(above_minimum, divisor),
            "INT_MIN + 1 / -1 is representable at {bits:?}"
        );
    }
}

#[test]
fn test_unsigned_div_safe_zero_divisor_is_unsafe() {
    let context = Context::new();
    let zero = constant(&context, IntBits::B32, 0);
    assert!(!is_const_unsigned_div_safe(zero));
}

/// Any non-zero constant is safe, including one whose bit pattern reads as
/// negative: unsigned division has no `INT_MIN / -1` shape, so only zero
/// matters.
#[test]
fn test_unsigned_div_safe_non_zero_constants_are_safe_whatever_their_high_bit() {
    let context = Context::new();
    let one = constant(&context, IntBits::B32, 1);
    assert!(is_const_unsigned_div_safe(one));
    let all_ones = constant(&context, IntBits::B64, MINUS_ONE);
    assert!(is_const_unsigned_div_safe(all_ones));
    let high_bit = constant(&context, IntBits::B8, i64::from(i8::MIN));
    assert!(is_const_unsigned_div_safe(high_bit));
}
