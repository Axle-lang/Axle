//! Arithmetic, casts and predicates on constant operands, read back after the
//! fold the builder performs as each door emits.
//!
//! A folded constant is an exact answer, so each test states the value the door
//! must compute. A mutation that swaps a signedness, an operand, an opcode or a
//! boolean connective moves that value, and the test reddens. These pin the
//! semantics the printed-opcode tests in `arith_ops` cannot see: which of two
//! opcodes is named is one fact, and what it computes on given bits is another.

use axle_common::IntBits;

use crate::compare::Signedness;
use crate::ir::Context;
use crate::tests::i64_fn_fixture;
use crate::types::FloatBits;

const MINUS_ONE: i64 = -1;
const NEG_SEVEN: i64 = -7;
const NEG_EIGHT: i64 = -8;
const NEG_FOUR: i64 = -4;
const NEG_THREE: i64 = -3;
const THREE: i64 = 3;
const FIVE: i64 = 5;
const EIGHT: i64 = 8;
const HALF_STEP: f64 = 2.5;
const WIDE_PATTERN: u64 = 0x1_0000_0001;
const ALL_ONES_BYTE: u8 = 0xFF;
const BYTE_MAX: u64 = 255;
/// `2^63 - 4`: the unsigned reading of `-8` shifted right once, and of `-7`
/// divided by two (the quotient floors at the same value).
const HALF_OF_UNSIGNED_MINUS_EIGHT: u64 = 9_223_372_036_854_775_804;

#[test]
fn test_int_min_signed_reads_minus_one_as_the_smaller() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let least = fb
        .int_min(
            Signedness::Signed,
            fb.const_i64(MINUS_ONE),
            fb.const_i64(1),
            "least",
        )
        .expect("a minimum of two constants builds");
    assert_eq!(least.sign_extended(), Some(MINUS_ONE));
}

#[test]
fn test_int_min_unsigned_reads_all_ones_as_the_larger() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let least = fb
        .int_min(
            Signedness::Unsigned,
            fb.const_i64(MINUS_ONE),
            fb.const_i64(1),
            "least",
        )
        .expect("a minimum of two constants builds");
    assert_eq!(least.zero_extended(), Some(1));
}

#[test]
fn test_int_max_signed_reads_one_as_the_larger() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let greatest = fb
        .int_max(
            Signedness::Signed,
            fb.const_i64(MINUS_ONE),
            fb.const_i64(1),
            "greatest",
        )
        .expect("a maximum of two constants builds");
    assert_eq!(greatest.sign_extended(), Some(1));
}

#[test]
fn test_int_max_unsigned_reads_all_ones_as_the_larger() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let greatest = fb
        .int_max(
            Signedness::Unsigned,
            fb.const_i64(MINUS_ONE),
            fb.const_i64(1),
            "greatest",
        )
        .expect("a maximum of two constants builds");
    assert_eq!(greatest.zero_extended(), Some(u64::MAX));
}

#[test]
fn test_select_on_a_true_constant_answers_the_then_arm() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let picked = fb
        .select(
            fb.const_bool(true),
            fb.const_i64(NEG_SEVEN),
            fb.const_i64(THREE),
            "picked",
        )
        .expect("a select of constants builds");
    assert_eq!(picked.sign_extended(), Some(NEG_SEVEN));
}

#[test]
fn test_select_on_a_false_constant_answers_the_else_arm() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let picked = fb
        .select(
            fb.const_bool(false),
            fb.const_i64(NEG_SEVEN),
            fb.const_i64(THREE),
            "picked",
        )
        .expect("a select of constants builds");
    assert_eq!(picked.sign_extended(), Some(THREE));
}

#[test]
fn test_cond_not_of_a_true_constant_folds_to_false() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let negated = fb
        .cond_not(fb.const_bool(true), "not")
        .expect("a negation of a constant builds");
    assert!(negated.is_const_false(), "not true is false");
}

#[test]
fn test_cond_and_of_true_and_false_folds_to_false() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let both = fb
        .cond_and(fb.const_bool(true), fb.const_bool(false), "and")
        .expect("a conjunction of constants builds");
    assert!(both.is_const_false(), "true and false is false");
}

#[test]
fn test_cond_or_of_true_and_false_folds_to_true() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let either = fb
        .cond_or(fb.const_bool(true), fb.const_bool(false), "or")
        .expect("a disjunction of constants builds");
    assert!(either.is_const_true(), "true or false is true");
}

#[test]
fn test_int_neg_of_five_folds_to_minus_five() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let negated = fb
        .int_neg(fb.const_i64(FIVE), "neg")
        .expect("a negation of a constant builds");
    assert_eq!(negated.sign_extended(), Some(-FIVE));
}

#[test]
fn test_float_neg_of_a_constant_flips_its_sign() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let negated = fb
        .float_neg(fb.const_float(FloatBits::B64, HALF_STEP), "neg")
        .expect("a negation of a constant builds");
    assert_eq!(negated.constant(), Some(-HALF_STEP));
}

#[test]
fn test_int_truncate_drops_the_high_word_of_a_constant() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();

    let narrowed = fb
        .int_truncate(fb.const_u64(WIDE_PATTERN), i32t, "t")
        .expect("a truncation of a constant builds");
    assert_eq!(narrowed.bits(), 32, "the result is the width asked for");
    assert_eq!(
        narrowed.zero_extended(),
        Some(1),
        "the high word is dropped"
    );
}

#[test]
fn test_int_s_extend_of_an_all_ones_byte_reads_minus_one() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let widened = fb
        .int_s_extend(fb.const_byte(ALL_ONES_BYTE), i64t, "s")
        .expect("a sign-extension of a constant builds");
    assert_eq!(widened.sign_extended(), Some(MINUS_ONE));
}

#[test]
fn test_int_z_extend_of_an_all_ones_byte_reads_255() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let widened = fb
        .int_z_extend(fb.const_byte(ALL_ONES_BYTE), i64t, "z")
        .expect("a zero-extension of a constant builds");
    assert_eq!(widened.zero_extended(), Some(BYTE_MAX));
}

#[test]
fn test_int_to_float_signed_reads_minus_one_as_negative() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let read = fb
        .int_to_float(
            fb.const_i64(MINUS_ONE),
            fb.float_type(FloatBits::B64),
            Signedness::Signed,
            "f",
        )
        .expect("a conversion of a constant builds");
    assert_eq!(read.constant(), Some(MINUS_ONE as f64));
}

#[test]
fn test_int_to_float_unsigned_reads_all_ones_as_two_to_the_64() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let read = fb
        .int_to_float(
            fb.const_u64(u64::MAX),
            fb.float_type(FloatBits::B64),
            Signedness::Unsigned,
            "f",
        )
        .expect("a conversion of a constant builds");
    assert_eq!(read.constant(), Some(u64::MAX as f64));
}

#[test]
fn test_signed_div_and_rem_round_toward_zero_and_keep_the_sign() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let quotient = fb
        .int_signed_div(fb.const_i64(NEG_SEVEN), fb.const_i64(2), "q")
        .expect("a division of constants builds");
    let remainder = fb
        .int_signed_rem(fb.const_i64(NEG_SEVEN), fb.const_i64(THREE), "r")
        .expect("a remainder of constants builds");
    assert_eq!(quotient.sign_extended(), Some(NEG_THREE));
    assert_eq!(remainder.sign_extended(), Some(MINUS_ONE));
}

#[test]
fn test_unsigned_div_and_rem_read_the_same_bits_as_a_pattern() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let pattern = NEG_SEVEN as u64;

    let quotient = fb
        .int_unsigned_div(fb.const_u64(pattern), fb.const_u64(2), "q")
        .expect("a division of constants builds");
    let remainder = fb
        .int_unsigned_rem(fb.const_u64(pattern), fb.const_u64(THREE as u64), "r")
        .expect("a remainder of constants builds");
    assert_eq!(quotient.zero_extended(), Some(HALF_OF_UNSIGNED_MINUS_EIGHT));
    assert_eq!(remainder.zero_extended(), Some(0));
}

#[test]
fn test_right_shift_signed_fills_with_the_sign_bit() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let shifted = fb
        .right_shift(
            fb.const_i64(NEG_EIGHT),
            fb.const_i64(1),
            Signedness::Signed,
            "shr",
        )
        .expect("a shift of a constant builds");
    assert_eq!(shifted.sign_extended(), Some(NEG_FOUR));
}

#[test]
fn test_right_shift_unsigned_fills_with_zero() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let shifted = fb
        .right_shift(
            fb.const_i64(NEG_EIGHT),
            fb.const_i64(1),
            Signedness::Unsigned,
            "shr",
        )
        .expect("a shift of a constant builds");
    assert_eq!(shifted.zero_extended(), Some(HALF_OF_UNSIGNED_MINUS_EIGHT));
}

#[test]
fn test_int_add_past_i64_max_wraps_to_min() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let wrapped = fb
        .int_add(fb.const_i64(i64::MAX), fb.const_i64(1), "sum")
        .expect("an addition of constants builds");
    assert_eq!(wrapped.sign_extended(), Some(i64::MIN));
}

#[test]
fn test_int_mul_of_min_by_two_wraps_to_zero() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let wrapped = fb
        .int_mul(fb.const_i64(i64::MIN), fb.const_i64(2), "product")
        .expect("a multiplication of constants builds");
    assert_eq!(wrapped.sign_extended(), Some(0));
}

#[test]
fn test_left_shift_by_three_multiplies_by_eight() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let shifted = fb
        .left_shift(fb.const_i64(1), fb.const_i64(THREE), "shl")
        .expect("a shift of a constant builds");
    assert_eq!(shifted.sign_extended(), Some(EIGHT));
}
