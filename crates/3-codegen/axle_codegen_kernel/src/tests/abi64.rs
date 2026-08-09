//! [`Abi64Encoding`] — the reciprocity law, per encoding.
//!
//! The bug this engine exists to make impossible is an encode and a decode
//! that disagree: a value corrupted crossing a thread boundary, surfacing
//! far from the site that encoded it. The law is therefore the test, and it
//! is checked as a *value* equality, not a type equality — `widen` and
//! `narrow` on constant operands fold, so the round trip can be read back
//! as a number.
//!
//! The direction chosen is `widen(narrow(raw)) == raw`, starting from the
//! slot: every witness is a bit pattern the encoding can carry, and the
//! comparison is between two `i64` constants whatever the encoding in
//! between. A signed encoding widened with a zero-extension (the classic
//! inversion) fails on the negative witness.

use inkwell::context::Context;

use crate::builder::{Abi64Encoding, FnBuilder};
use crate::{expect_int, IrError};

/// An encoding paired with an `i64` bit pattern it can carry exactly.
struct RoundTrip {
    encoding: Abi64Encoding,
    /// The witness, as the raw `i64` slot content.
    raw: u64,
    /// What the witness is, for a failure message.
    what: &'static str,
}

/// The witnesses. Each is chosen to break a plausible wrong implementation:
/// a negative signed value breaks a zero-extending widen, an all-ones
/// unsigned value breaks a sign-extending one, and the float patterns break
/// a numeric conversion standing in for a bit-preserving one.
fn round_trips() -> [RoundTrip; 7] {
    [
        RoundTrip {
            encoding: Abi64Encoding::SignedInt { bits: 8 },
            raw: (-5i64) as u64,
            what: "a negative i8",
        },
        RoundTrip {
            encoding: Abi64Encoding::SignedInt { bits: 64 },
            raw: (-1i64) as u64,
            what: "a full-width negative i64",
        },
        RoundTrip {
            encoding: Abi64Encoding::UnsignedInt { bits: 1 },
            raw: 1,
            what: "a set boolean",
        },
        RoundTrip {
            encoding: Abi64Encoding::UnsignedInt { bits: 32 },
            raw: u32::MAX as u64,
            what: "an all-ones u32",
        },
        RoundTrip {
            encoding: Abi64Encoding::UnsignedInt { bits: 32 },
            raw: 0,
            what: "a zero u32",
        },
        // 3.5f64 — an exact binary fraction, so the bit pattern is stable.
        RoundTrip {
            encoding: Abi64Encoding::FloatBits { bits: 64 },
            raw: 0x400C_0000_0000_0000,
            what: "3.5 as f64 bits",
        },
        // 1.5f64: exactly representable in f32, so the fpext/fptrunc pair
        // the 32-bit encoding rides is lossless on it.
        RoundTrip {
            encoding: Abi64Encoding::FloatBits { bits: 32 },
            raw: 0x3FF8_0000_0000_0000,
            what: "1.5 as f64 bits, exact in f32",
        },
    ]
}

/// `widen(narrow(raw)) == raw` for every encoding that carries a value.
///
/// The whole point of deriving both directions from one enum: this is
/// checkable at all. Two hand-written `match`es have no shared vocabulary
/// to express it in.
#[test]
fn test_abi64_widen_of_narrow_returns_the_original_slot_for_every_encoding() {
    let ctx = Context::create();
    let (_module, builder, _f) = super::i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64_ty = ctx.i64_type();

    for case in round_trips() {
        let raw = i64_ty.const_int(case.raw, false);
        let narrowed = fb
            .narrow_from_abi64(raw, case.encoding, "narrow")
            .unwrap_or_else(|e| panic!("narrow of {} must succeed: {e:?}", case.what));
        let widened = fb
            .widen_to_abi64(narrowed, case.encoding, "widen")
            .unwrap_or_else(|e| panic!("widen of {} must succeed: {e:?}", case.what));

        assert_eq!(
            widened.get_zero_extended_constant(),
            Some(case.raw),
            "{:?} must round-trip {} unchanged",
            case.encoding,
            case.what
        );
    }
}

/// A pointer has no constant form to fold, so its round trip is checked on
/// a real parameter: the value comes back a pointer, and the module holding
/// the `ptrtoint` / `inttoptr` pair verifies.
#[test]
fn test_abi64_pointer_round_trip_returns_a_pointer_and_verifies() {
    let ctx = Context::create();
    let module = ctx.create_module("abi64_ptr");
    let builder = ctx.create_builder();
    let ptr_ty = ctx.ptr_type(inkwell::AddressSpace::default());
    let f = module.add_function("f", ptr_ty.fn_type(&[ptr_ty.into()], false), None);
    builder.position_at_end(ctx.append_basic_block(f, "entry"));
    let fb = FnBuilder::new(&ctx, &builder);
    let p = f.get_nth_param(0).expect("one parameter");

    for encoding in [Abi64Encoding::Pointer, Abi64Encoding::Boxed] {
        let raw = fb
            .widen_to_abi64(p, encoding, "as.i64")
            .expect("a pointer widens");
        assert_eq!(
            raw.get_type().get_bit_width(),
            64,
            "{encoding:?} must produce the i64 slot"
        );
        let back = fb
            .narrow_from_abi64(raw, encoding, "as.ptr")
            .expect("the slot narrows back");
        assert!(
            back.is_pointer_value(),
            "{encoding:?} must decode back to a pointer"
        );
    }
    fb.ret(Some(&p)).expect("ret");
    assert_valid!(module);
}

/// `Boxed` announces that the caller owns the box; the kernel only moves
/// its address. Nothing else in the enum claims that.
#[test]
fn test_abi64_needs_box_is_true_only_for_the_boxed_encoding() {
    assert!(Abi64Encoding::Boxed.needs_box());
    for encoding in [
        Abi64Encoding::Unit,
        Abi64Encoding::Pointer,
        Abi64Encoding::SignedInt { bits: 32 },
        Abi64Encoding::UnsignedInt { bits: 8 },
        Abi64Encoding::FloatBits { bits: 64 },
    ] {
        assert!(
            !encoding.needs_box(),
            "{encoding:?} transports its own value, no box involved"
        );
    }
}

/// `Unit` carries nothing: widening ignores its operand and yields the
/// conventional zero, narrowing yields that zero back.
#[test]
fn test_abi64_unit_widens_to_zero_and_narrows_back_to_zero() {
    let ctx = Context::create();
    let (_module, builder, _f) = super::i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    let widened = fb
        .widen_to_abi64(
            ctx.i32_type().const_int(7, false).into(),
            Abi64Encoding::Unit,
            "unit",
        )
        .expect("unit ignores its operand");
    assert_eq!(widened.get_zero_extended_constant(), Some(0));

    let narrowed = fb
        .narrow_from_abi64(ctx.i64_type().const_zero(), Abi64Encoding::Unit, "unit")
        .expect("unit narrows");
    assert_eq!(
        expect_int(narrowed, "unit narrows to the conventional zero")
            .expect("an integer zero")
            .get_zero_extended_constant(),
        Some(0)
    );
}

/// Degenerate value: an integer encoding handed a float. Refused before any
/// IR is emitted rather than producing a `bitcast` nobody asked for.
#[test]
fn test_abi64_widen_with_a_mismatched_value_kind_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, _f) = super::i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    let float = ctx.f64_type().const_float(1.0).into();
    assert!(matches!(
        fb.widen_to_abi64(float, Abi64Encoding::SignedInt { bits: 32 }, "bad"),
        Err(IrError::Shape { .. })
    ));

    let int = ctx.i32_type().const_int(1, false).into();
    assert!(matches!(
        fb.widen_to_abi64(int, Abi64Encoding::FloatBits { bits: 64 }, "bad"),
        Err(IrError::Shape { .. })
    ));
    assert!(matches!(
        fb.widen_to_abi64(int, Abi64Encoding::Pointer, "bad"),
        Err(IrError::Shape { .. })
    ));
}

/// Degenerate width: the value is an integer, but not the width the
/// encoding declares. Left unchecked, the narrow side would truncate to the
/// declared width and silently drop the extra bits.
#[test]
fn test_abi64_widen_with_an_unexpected_int_width_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, _f) = super::i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    let i32_value = ctx.i32_type().const_int(1, false).into();
    match fb.widen_to_abi64(i32_value, Abi64Encoding::SignedInt { bits: 16 }, "bad") {
        Err(IrError::Shape { invariant: msg, .. }) => assert!(
            msg.contains("width"),
            "the refusal must name the width disagreement; got: {msg}"
        ),
        other => panic!("an i32 under an i16 encoding must be refused, got {other:?}"),
    }
}

/// Degenerate slot: narrowing reads the ABI slot, which is `i64` by
/// definition. Anything else means the caller read the value from somewhere
/// that is not the slot.
#[test]
fn test_abi64_narrow_from_a_non_i64_slot_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, _f) = super::i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    let too_narrow = ctx.i32_type().const_int(1, false);
    assert!(matches!(
        fb.narrow_from_abi64(too_narrow, Abi64Encoding::SignedInt { bits: 32 }, "bad"),
        Err(IrError::Shape { .. })
    ));
}

/// Degenerate encoding: a width the slot cannot carry. Refused on both
/// directions, before any IR is emitted.
#[test]
fn test_abi64_out_of_domain_widths_are_shape_errors_in_both_directions() {
    let ctx = Context::create();
    let (_module, builder, _f) = super::i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let raw = ctx.i64_type().const_zero();
    let value = ctx.i64_type().const_zero().into();

    for encoding in [
        Abi64Encoding::SignedInt { bits: 0 },
        Abi64Encoding::UnsignedInt { bits: 128 },
        Abi64Encoding::FloatBits { bits: 16 },
    ] {
        assert!(
            matches!(
                fb.narrow_from_abi64(raw, encoding, "bad"),
                Err(IrError::Shape { .. })
            ),
            "{encoding:?} must be refused on narrow"
        );
        assert!(
            matches!(
                fb.widen_to_abi64(value, encoding, "bad"),
                Err(IrError::Shape { .. })
            ),
            "{encoding:?} must be refused on widen"
        );
    }
}
