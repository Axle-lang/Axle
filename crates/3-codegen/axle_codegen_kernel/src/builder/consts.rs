//! Minting an integer constant against the type that will hold it.
//!
//! Entry: an LLVM integer type and a value. Exit: a constant of that type, or
//! a refusal naming the value and the window. Nothing is emitted — a constant
//! is a value in the type system, not an instruction — which is why these are
//! free functions rather than [`FnBuilder`](super::FnBuilder) methods: a
//! module-global initialiser has no builder, and a door it cannot reach is a
//! door that leaves it on raw inkwell.
//!
//! # What inkwell's own door does not ask
//!
//! `IntType::const_int(value: u64, sign_extend: bool)` has two defects in one
//! signature, and both are the kind that produce a wrong program rather than a
//! failing one:
//!
//! `IntType::const_int(value: u64, sign_extend: bool)` asks for a `u64` and a
//! flag, and checks neither against the type.
//!
//! **Nothing checks that the value fits.** `i8_type().const_int(300, false)`
//! is `44`, silently. That is the same loss the front end refuses at a
//! narrowing `as`, arriving instead at the site that mints the constant, where
//! no analysis is left to catch it. [`int`] takes an `i128` and refuses a value
//! the width does not hold.
//!
//! **And `sign_extend` is inert at this call shape**, which is the more useful
//! half to know. The flag decides how a `u64` *narrower than the target* is
//! widened; a value passed as its full two's-complement pattern is already as
//! wide as the door accepts, so LLVM truncates to the type and the flag
//! changes no bit for any width up to 64. It is not a hazard, it is a
//! parameter that does nothing — and a parameter that does nothing at every
//! call site is one a reader will eventually believe in. It has no spelling
//! here, and `test_int_ignores_the_extension_flag_at_this_call_shape` is what
//! keeps that true rather than assumed.
//!
//! # Which reading the window takes
//!
//! An LLVM integer type carries a width and no signedness, so the window is
//! [`IntWindow::either_reading`] — `[-128, 255]` at eight bits. `0xFF` and
//! `-1` are both eight-bit values, and a rule admitting one and refusing the
//! other would reject writing a byte pattern. It is the same union the front
//! end's provable-truncation refusal takes, so a constant the back end mints
//! and a cast the front end refuses answer to one definition of "fits".
//!
//! # Which way conservative runs
//!
//! Towards **refusing**. A rejected constant is a typed error at the site that
//! asked for it, naming the value and the window; an accepted wrong one is a
//! literal in the emitted program that no later pass has any reason to
//! question. There is no third outcome to trade against.

use inkwell::types::{IntType, PointerType};
use inkwell::values::{IntValue, PointerValue};

use super::{IntWindow, IrError, IrResult};

/// The value is not one the type's width holds under either reading.
const VALUE_OUTSIDE_WIDTH: &str = "int_const: the type's width holds no such value";

/// The width has no representable window — over 64 bits, which LLVM's
/// `u64`-taking constant door could not carry regardless.
const WIDTH_HAS_NO_WINDOW: &str = "int_const: no window for a width past 64 bits";

/// `value` as a constant of `ty`.
///
/// # Errors
/// [`IrError::Shape`] when `ty`'s width holds no such value under either
/// reading, or when that width is past 64 bits. The detail names the value and
/// the window, in the order a reader needs them.
pub fn int(ty: IntType<'_>, value: i128) -> IrResult<IntValue<'_>> {
    let bits = ty.get_bit_width();
    let window = IntWindow::either_reading(bits)
        .ok_or_else(|| IrError::shape_detail(WIDTH_HAS_NO_WINDOW, format!("i{bits}")))?;
    if !window.holds(value) {
        return Err(IrError::shape_detail(
            VALUE_OUTSIDE_WIDTH,
            format!(
                "{value} is not an i{bits}: {}..={} read signed or unsigned",
                window.min, window.max
            ),
        ));
    }
    // `value as u64` is the full two's-complement pattern, so LLVM truncates
    // it to `bits` and the extension flag has nothing left to decide — see the
    // module doc, and the test that pins it.
    Ok(ty.const_int(value as u64, value < 0))
}

/// The all-zero constant of `ty` — the same value [`int`] mints for `0`,
/// spelled for the site that means "empty" rather than "the number zero".
pub fn zero(ty: IntType<'_>) -> IntValue<'_> {
    ty.const_zero()
}

/// The all-ones constant of `ty`: every bit set, whatever the width.
///
/// Not expressible through [`int`] without the caller computing the pattern,
/// which is the computation this exists to not repeat — and it is `-1` or
/// `2^n - 1` depending on a reading the type does not carry.
pub fn all_ones(ty: IntType<'_>) -> IntValue<'_> {
    ty.const_all_ones()
}

/// The null pointer of `ty`.
pub fn null_ptr(ty: PointerType<'_>) -> PointerValue<'_> {
    ty.const_null()
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::context::Context;
    use std::num::NonZeroU32;

    /// `custom_width_int_type` for a width the test states as a literal.
    fn int_ty(ctx: &Context, bits: u32) -> IntType<'_> {
        ctx.custom_width_int_type(NonZeroU32::new(bits).expect("a width is non-zero"))
            .expect("LLVM holds every width these tests name")
    }

    /// The failure this module exists to prevent: `300` reaching an `i8`.
    /// inkwell's own door answers `44` for it.
    #[test]
    fn test_int_value_past_the_width_is_refused() {
        let ctx = Context::create();
        let err = int(ctx.i8_type(), 300).expect_err("300 is not an i8");
        let rendered = format!("{err:?}");
        assert!(
            rendered.contains("300") && rendered.contains("-128") && rendered.contains("255"),
            "the refusal must name the value and both ends of the window: {rendered}"
        );
    }

    /// The other end, and the one a signed-only rule would have missed.
    #[test]
    fn test_int_value_below_the_width_is_refused() {
        let ctx = Context::create();
        assert!(int(ctx.i8_type(), -129).is_err());
    }

    /// A byte pattern and a negative are both eight-bit values. A window read
    /// one way only would refuse one of them, and refusing `0xFF as i8` is
    /// refusing how a byte is written.
    #[test]
    fn test_int_both_readings_of_the_width_are_accepted() {
        let ctx = Context::create();
        let i8_ty = ctx.i8_type();
        assert!(int(i8_ty, 255).is_ok(), "0xFF is an eight-bit value");
        assert!(int(i8_ty, -128).is_ok(), "so is -128");
    }

    /// The migration's contract: for every value inkwell's door already got
    /// right, this one produces the identical constant. A refactor of the call
    /// sites must not move a bit.
    #[test]
    fn test_int_reproduces_the_raw_constant_for_every_accepted_value() {
        let ctx = Context::create();
        for (bits, value) in [
            (1u32, 0i128),
            (1, 1),
            (1, -1),
            (8, 0),
            (8, 127),
            (8, 128),
            (8, 255),
            (8, -1),
            (8, -128),
            (32, 2_147_483_647),
            (32, -2_147_483_648),
            (32, 4_294_967_295),
            (64, i64::MAX as i128),
            (64, i64::MIN as i128),
        ] {
            let ty = int_ty(&ctx, bits);
            let minted = int(ty, value).unwrap_or_else(|e| panic!("i{bits} {value}: {e:?}"));
            let raw = ty.const_int(value as u64, value < 0);
            assert_eq!(
                minted.get_zero_extended_constant(),
                raw.get_zero_extended_constant(),
                "i{bits} {value} must mint the bits the raw door mints"
            );
        }
    }

    /// The claim the module doc rests on: at this call shape the extension
    /// flag decides nothing. Without it, "the bool is not a hazard" is a
    /// sentence in a comment, and the day a caller passes a narrower pattern
    /// it becomes a wrong one.
    #[test]
    fn test_int_ignores_the_extension_flag_at_this_call_shape() {
        let ctx = Context::create();
        for (bits, value) in [
            (1u32, -1i128),
            (8, -1),
            (8, -128),
            (8, 255),
            (32, -2_147_483_648),
            (64, i64::MIN as i128),
            (64, -1),
        ] {
            let ty = int_ty(&ctx, bits);
            assert_eq!(
                ty.const_int(value as u64, true)
                    .get_zero_extended_constant(),
                ty.const_int(value as u64, false)
                    .get_zero_extended_constant(),
                "i{bits} {value}: the flag must decide nothing on a full pattern"
            );
        }
    }

    /// A width LLVM's `u64` door could not carry is refused rather than
    /// truncated to the low 64 bits.
    #[test]
    fn test_int_width_past_sixty_four_bits_is_refused() {
        let ctx = Context::create();
        assert!(int(int_ty(&ctx, 128), 1).is_err());
    }

    #[test]
    fn test_zero_and_all_ones_are_the_width_s_own() {
        let ctx = Context::create();
        let ty = ctx.i8_type();
        assert_eq!(zero(ty).get_zero_extended_constant(), Some(0));
        assert_eq!(all_ones(ty).get_zero_extended_constant(), Some(255));
    }
}
