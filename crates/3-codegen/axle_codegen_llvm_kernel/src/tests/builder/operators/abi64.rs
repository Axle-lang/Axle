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

use axle_common::IntBits;

use crate::calls::FnParams;
use crate::downcast::expect_int;
use crate::ir::{Context, IrError};
use crate::types::FloatBits;
use crate::widths::Abi64Encoding;
use crate::widths::SignFill;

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
    let ctx = Context::new();
    let (_module, builder, _f) = crate::tests::i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64_ty = ctx.types().int(IntBits::B64);

    for case in round_trips() {
        let raw = i64_ty.const_bits(case.raw, SignFill::Zeroed);
        let narrowed = fb
            .narrow_from_abi64(raw, case.encoding, "narrow")
            .unwrap_or_else(|e| panic!("narrow of {} must succeed: {e:?}", case.what));
        let widened = fb
            .widen_to_abi64(narrowed, case.encoding, "widen")
            .unwrap_or_else(|e| panic!("widen of {} must succeed: {e:?}", case.what));

        assert_eq!(
            widened.zero_extended(),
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
    let ctx = Context::new();
    let module = ctx.open_module("abi64_ptr");
    let builder = ctx.open_builder();
    let ptr_ty = ctx.types().pointer();
    let f = module.declare_function("f", FnParams::new().and(ptr_ty).fn_type(ptr_ty), None);
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    let fb = builder.ir();
    let p = f.param(0).expect("one parameter");

    for encoding in [Abi64Encoding::Pointer, Abi64Encoding::Boxed] {
        let raw = fb
            .widen_to_abi64(p, encoding, "as.i64")
            .expect("a pointer widens");
        assert_eq!(raw.bits(), 64, "{encoding:?} must produce the i64 slot");
        let back = fb
            .narrow_from_abi64(raw, encoding, "as.ptr")
            .expect("the slot narrows back");
        assert!(
            back.as_pointer().is_some(),
            "{encoding:?} must decode back to a pointer"
        );
    }
    fb.ret(Some(p)).expect("ret");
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
    let ctx = Context::new();
    let (_module, builder, _f) = crate::tests::i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let widened = fb
        .widen_to_abi64(
            ctx.types()
                .int(IntBits::B32)
                .const_bits(7, SignFill::Zeroed)
                .into(),
            Abi64Encoding::Unit,
            "unit",
        )
        .expect("unit ignores its operand");
    assert_eq!(widened.zero_extended(), Some(0));

    let narrowed = fb
        .narrow_from_abi64(
            ctx.types().int(IntBits::B64).const_zero(),
            Abi64Encoding::Unit,
            "unit",
        )
        .expect("unit narrows");
    assert_eq!(
        expect_int(narrowed, "unit narrows to the conventional zero")
            .expect("an integer zero")
            .zero_extended(),
        Some(0)
    );
}

/// Degenerate value: an integer encoding handed a float. Refused before any
/// IR is emitted rather than producing a `bitcast` nobody asked for.
#[test]
fn test_abi64_widen_with_a_mismatched_value_kind_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = crate::tests::i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let float = ctx.types().float(FloatBits::B64).const_value(1.0).into();
    assert!(matches!(
        fb.widen_to_abi64(float, Abi64Encoding::SignedInt { bits: 32 }, "bad"),
        Err(IrError::Shape { .. })
    ));

    let int = ctx
        .types()
        .int(IntBits::B32)
        .const_bits(1, SignFill::Zeroed)
        .into();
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
    let ctx = Context::new();
    let (_module, builder, _f) = crate::tests::i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let i32_value = ctx
        .types()
        .int(IntBits::B32)
        .const_bits(1, SignFill::Zeroed)
        .into();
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
    let ctx = Context::new();
    let (_module, builder, _f) = crate::tests::i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let too_narrow = ctx
        .types()
        .int(IntBits::B32)
        .const_bits(1, SignFill::Zeroed);
    assert!(matches!(
        fb.narrow_from_abi64(too_narrow, Abi64Encoding::SignedInt { bits: 32 }, "bad"),
        Err(IrError::Shape { .. })
    ));
}

/// Degenerate encoding: a width the slot cannot carry. Refused on both
/// directions, before any IR is emitted.
#[test]
fn test_abi64_out_of_domain_widths_are_shape_errors_in_both_directions() {
    let ctx = Context::new();
    let (_module, builder, _f) = crate::tests::i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let raw = ctx.types().int(IntBits::B64).const_zero();
    let value = ctx.types().int(IntBits::B64).const_zero().into();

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

/// The integer width domain, swept across its whole boundary: the narrowest
/// carrier (1), an odd width no type has (7), the byte, one below the slot
/// (63) and the slot itself (64) must all round-trip; 65 and 127 — the
/// widths *just* past the ceiling — must be refused.
///
/// The out-of-domain half is what the existing `bits: 128` case cannot
/// establish: a bound written `bits > 127` or `bits >= 128` rejects 128 and
/// accepts 65, and the accepted 65 would then be sign-extended into a
/// **narrowing** the encoding calls a widening.
#[test]
fn test_abi64_integer_widths_round_trip_up_to_the_slot_and_are_refused_past_it() {
    let ctx = Context::new();
    let (_module, builder, _f) = crate::tests::i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);

    for bits in [1u32, 7, 8, 63, 64] {
        // The all-ones pattern of `bits` bits: the witness that separates a
        // sign-extending widen from a zero-extending one at every width.
        let raw = i64t.const_bits(u64::MAX >> (64 - bits), SignFill::Zeroed);
        for encoding in [
            Abi64Encoding::SignedInt { bits },
            Abi64Encoding::UnsignedInt { bits },
        ] {
            let narrowed = fb
                .narrow_from_abi64(raw, encoding, "n")
                .unwrap_or_else(|e| panic!("{encoding:?} must narrow, got {e:?}"));
            let widened = fb
                .widen_to_abi64(narrowed, encoding, "w")
                .unwrap_or_else(|e| panic!("{encoding:?} must widen, got {e:?}"));
            let want = match encoding {
                // Sign-extending an all-ones `bits`-wide value fills the slot.
                Abi64Encoding::SignedInt { .. } => u64::MAX,
                _ => u64::MAX >> (64 - bits),
            };
            assert_eq!(
                widened.zero_extended(),
                Some(want),
                "{encoding:?} must round-trip its own all-ones witness"
            );
        }
    }

    let value = i64t.const_zero().into();
    let raw = i64t.const_zero();
    for bits in [65u32, 127] {
        for encoding in [
            Abi64Encoding::SignedInt { bits },
            Abi64Encoding::UnsignedInt { bits },
        ] {
            assert!(
                matches!(
                    fb.widen_to_abi64(value, encoding, "bad"),
                    Err(IrError::Shape { .. })
                ),
                "{encoding:?} is past the slot's ceiling and must be refused on widen"
            );
            assert!(
                matches!(
                    fb.narrow_from_abi64(raw, encoding, "bad"),
                    Err(IrError::Shape { .. })
                ),
                "{encoding:?} is past the slot's ceiling and must be refused on narrow"
            );
        }
    }
}

/// `Boxed` transports an address, so its widen must refuse a non-pointer for
/// the same reason `Pointer` does. The two share an arm, and a refactor that
/// split them could leave `Boxed` unguarded — where the value silently
/// becomes an address the consumer dereferences.
#[test]
fn test_abi64_boxed_widen_refuses_a_non_pointer_value() {
    let ctx = Context::new();
    let (_module, builder, _f) = crate::tests::i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let int = ctx
        .types()
        .int(IntBits::B64)
        .const_bits(1, SignFill::Zeroed)
        .into();
    assert!(
        matches!(
            fb.widen_to_abi64(int, Abi64Encoding::Boxed, "bad"),
            Err(IrError::Shape { .. })
        ),
        "a Boxed encoding transports a box address, not an integer"
    );
    let float = ctx.types().float(FloatBits::B64).const_value(1.0).into();
    assert!(
        matches!(
            fb.widen_to_abi64(float, Abi64Encoding::Boxed, "bad"),
            Err(IrError::Shape { .. })
        ),
        "a Boxed encoding transports a box address, not a float"
    );
}
