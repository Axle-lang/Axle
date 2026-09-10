//! Typed constant helpers and the type-side `expect_*_type` matrix.
//!
//! Two families that spare high-level codegen the raw
//! `context.iN_type().const_int(…)` / `.into_int_type()` spellings. The
//! constants are pure construction (they cannot fail), so the tests assert
//! width and value directly. The `expect_*_type` downcasts are the type-side
//! twin of the value-side `expect_*` family, so — like [`super::downcasts`] —
//! each is fed **every** `BasicTypeEnum` kind: the one it names must pass, the
//! six others must come back as `IrError::Shape` carrying the caller's
//! invariant verbatim, which is what catches an arm quietly dropped from an
//! exhaustive `match`.
//!
//! The constants split in two, and the tests below say which is which: the
//! width-named helpers are *patterns* and truncate by contract, while
//! `const_exact` is the *value* door and refuses what the width does not hold
//! (see [`crate::builder::consts`]).

use std::num::NonZeroU32;

use inkwell::context::Context;
use inkwell::types::{BasicTypeEnum, IntType};

use super::i64_fn_fixture;
use crate::builder::{
    expect_array_type, expect_float_type, expect_int_type, expect_ptr_type, expect_struct_type,
    expect_vector_type,
};
use crate::{FnBuilder, IrError};

#[test]
fn test_const_i8_carries_the_i8_width_and_value() {
    let ctx = Context::create();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    let c = fb.const_i8(-1);
    assert_eq!(
        c.get_type().get_bit_width(),
        8,
        "const_i8 must be 8 bits wide"
    );
    assert_eq!(
        c.get_sign_extended_constant(),
        Some(-1),
        "a negative i8 must sign-extend back to its value"
    );
}

#[test]
fn test_const_i16_carries_the_i16_width_and_value() {
    let ctx = Context::create();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    let c = fb.const_i16(-300);
    assert_eq!(c.get_type().get_bit_width(), 16);
    assert_eq!(c.get_sign_extended_constant(), Some(-300));
}

#[test]
fn test_const_i32_carries_the_i32_width_and_value() {
    let ctx = Context::create();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    let c = fb.const_i32(-70000);
    assert_eq!(c.get_type().get_bit_width(), 32);
    assert_eq!(c.get_sign_extended_constant(), Some(-70000));
}

#[test]
fn test_const_i64_carries_the_i64_width_and_value() {
    let ctx = Context::create();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    let c = fb.const_i64(-9_000_000_000);
    assert_eq!(c.get_type().get_bit_width(), 64);
    assert_eq!(c.get_sign_extended_constant(), Some(-9_000_000_000));
}

#[test]
fn test_const_u64_carries_the_unsigned_value() {
    let ctx = Context::create();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    // A value above i64::MAX must round-trip as unsigned, not fold to a
    // negative through a sign-extend the caller did not ask for.
    let c = fb.const_u64(0xFFFF_FFFF_FFFF_FFFF);
    assert_eq!(c.get_type().get_bit_width(), 64);
    assert_eq!(
        c.get_zero_extended_constant(),
        Some(0xFFFF_FFFF_FFFF_FFFF),
        "const_u64 must preserve the unsigned bit pattern"
    );
}

#[test]
fn test_const_null_is_a_null_pointer() {
    let ctx = Context::create();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    assert!(
        fb.const_null().is_null(),
        "const_null must be the null pointer"
    );
}

#[test]
fn test_const_all_ones_sets_every_bit() {
    let ctx = Context::create();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    // All-ones of i8 is 0xFF unsigned (-1 two's-complement); both readings
    // must agree so a caller can mask against it whichever way it reads.
    let c = fb.const_all_ones(ctx.i8_type());
    assert_eq!(c.get_type().get_bit_width(), 8);
    assert_eq!(c.get_zero_extended_constant(), Some(0xFF));
    assert_eq!(c.get_sign_extended_constant(), Some(-1));
}

#[test]
fn test_const_int_of_zero_extends_when_unsigned() {
    let ctx = Context::create();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    let c = fb.const_int_of(ctx.i32_type(), 200, false);
    assert_eq!(c.get_type().get_bit_width(), 32);
    assert_eq!(
        c.get_zero_extended_constant(),
        Some(200),
        "an unsigned build must not sign-extend the high bit"
    );
}

#[test]
fn test_const_int_of_sign_extends_when_requested() {
    let ctx = Context::create();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    // `sign_extend` is only observable when the type is wider than the 64-bit
    // `value` (for i32 the value is truncated, not extended). Into i128, the
    // top-bit-set `u64::MAX` sign-extends to all-ones (-1); zero-extend leaves
    // the high 64 bits clear, so the two differ and the sign-extended form
    // equals `const_all_ones`.
    let se = fb.const_int_of(ctx.i128_type(), u64::MAX, true);
    let ze = fb.const_int_of(ctx.i128_type(), u64::MAX, false);
    assert_ne!(
        se, ze,
        "sign_extend must fill the high 64 bits; zero_extend must not"
    );
    assert_eq!(
        se,
        fb.const_all_ones(ctx.i128_type()),
        "sign-extended u64::MAX is all-ones"
    );
}

/// One type of every [`BasicTypeEnum`] kind, tagged with its kind name so a
/// failure says which arm regressed — the type-side mirror of
/// `every_basic_value_kind`.
fn every_basic_type_kind(ctx: &Context) -> Vec<(&'static str, BasicTypeEnum<'_>)> {
    use inkwell::AddressSpace;

    let i64t = ctx.i64_type();
    vec![
        ("int", i64t.into()),
        ("float", ctx.f64_type().into()),
        ("ptr", ctx.ptr_type(AddressSpace::default()).into()),
        ("struct", ctx.struct_type(&[i64t.into()], false).into()),
        ("array", i64t.array_type(2).into()),
        ("vector", i64t.vec_type(4).into()),
        ("scalable_vector", i64t.scalable_vec_type(4).into()),
    ]
}

/// Drive one `expect_*_type` over the whole kind matrix: `$accepted` must be
/// the only kind that succeeds, every other must surface `$invariant` as a
/// `Shape` error. A macro (not a fn) because each `expect_*_type` returns a
/// different inkwell type whose lifetime is tied to the input's.
macro_rules! assert_only_type_kind_accepted {
    ($expect:path, $accepted:literal, $invariant:literal) => {{
        let ctx = Context::create();
        for (kind, ty) in every_basic_type_kind(&ctx) {
            let got = $expect(ty, $invariant);
            if kind == $accepted {
                assert!(
                    got.is_ok(),
                    "the {kind} type kind is what `{}` names: it must be accepted",
                    $invariant
                );
                continue;
            }
            match got {
                Err(IrError::Shape { invariant: msg, .. }) => assert_eq!(
                    msg, $invariant,
                    "the {kind} type kind must surface the caller's own invariant"
                ),
                Err(other) => panic!("the {kind} type kind must be a Shape error, got {other:?}"),
                Ok(_) => panic!("the {kind} type kind must not be accepted as {}", $accepted),
            }
        }
    }};
}

#[test]
fn test_expect_int_type_accepts_only_the_int_kind() {
    assert_only_type_kind_accepted!(expect_int_type, "int", "slot type must be an int");
}

#[test]
fn test_expect_float_type_accepts_only_the_float_kind() {
    assert_only_type_kind_accepted!(expect_float_type, "float", "fp slot must be a float type");
}

#[test]
fn test_expect_ptr_type_accepts_only_the_pointer_kind() {
    assert_only_type_kind_accepted!(expect_ptr_type, "ptr", "handle must be a pointer type");
}

#[test]
fn test_expect_struct_type_accepts_only_the_struct_kind() {
    assert_only_type_kind_accepted!(expect_struct_type, "struct", "layout must be a struct type");
}

#[test]
fn test_expect_vector_type_accepts_only_the_fixed_width_vector_kind() {
    // A scalable vector type is a distinct LLVM kind and must be refused, just
    // as its value-side twin refuses the scalable vector value.
    assert_only_type_kind_accepted!(
        expect_vector_type,
        "vector",
        "simd slot must be a vector type"
    );
}

#[test]
fn test_expect_array_type_accepts_only_the_array_kind() {
    // The one member of the family with no value-side twin, and the one an
    // inline `[a, b, c]` literal's backing storage is downcast through: a
    // struct accepted here would hand a lowerer an element count it does not
    // have.
    assert_only_type_kind_accepted!(
        expect_array_type,
        "array",
        "inline storage must be an array"
    );
}

/// `custom_width_int_type` for a width a test states as a literal.
fn int_ty(ctx: &Context, bits: u32) -> IntType<'_> {
    ctx.custom_width_int_type(NonZeroU32::new(bits).expect("a width is non-zero"))
        .expect("LLVM holds every width these tests name")
}

/// The failure this module exists to prevent: `300` reaching an `i8`.
/// inkwell's own door answers `44` for it.
#[test]
fn test_const_exact_value_past_the_width_is_refused() {
    let ctx = Context::create();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let err = fb
        .const_exact(ctx.i8_type(), 300)
        .expect_err("300 is not an i8");
    let rendered = format!("{err:?}");
    assert!(
        rendered.contains("300") && rendered.contains("-128") && rendered.contains("255"),
        "the refusal must name the value and both ends of the window: {rendered}"
    );
}

/// The other end, and the one a signed-only rule would have missed.
#[test]
fn test_const_exact_value_below_the_width_is_refused() {
    let ctx = Context::create();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    assert!(fb.const_exact(ctx.i8_type(), -129).is_err());
}

/// A byte pattern and a negative are both eight-bit values. A window read
/// one way only would refuse one of them, and refusing `0xFF as i8` is
/// refusing how a byte is written.
#[test]
fn test_const_exact_both_readings_of_the_width_are_accepted() {
    let ctx = Context::create();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i8_ty = ctx.i8_type();
    assert!(
        fb.const_exact(i8_ty, 255).is_ok(),
        "0xFF is an eight-bit value"
    );
    assert!(fb.const_exact(i8_ty, -128).is_ok(), "so is -128");
}

/// The migration's contract: for every value inkwell's door already got
/// right, this one produces the identical constant. A refactor of the call
/// sites must not move a bit.
#[test]
fn test_const_exact_reproduces_the_raw_constant_for_every_accepted_value() {
    let ctx = Context::create();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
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
        let minted = fb
            .const_exact(ty, value)
            .unwrap_or_else(|e| panic!("i{bits} {value}: {e:?}"));
        let raw = ty.const_int(value as u64, value < 0);
        assert_eq!(
            minted.get_zero_extended_constant(),
            raw.get_zero_extended_constant(),
            "i{bits} {value} must mint the bits the raw door mints"
        );
    }
}

/// `const_exact` hands LLVM the full two's-complement pattern, already as wide
/// as the door accepts, so the extension flag has no bit left to choose and
/// decides nothing at this call shape.
///
/// Asserted rather than assumed: a parameter that does nothing is one a reader
/// eventually believes in, and the day a caller passes a narrower pattern the
/// belief becomes wrong.
#[test]
fn test_const_exact_ignores_the_extension_flag_at_this_call_shape() {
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
fn test_const_exact_width_past_sixty_four_bits_is_refused() {
    let ctx = Context::create();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    assert!(fb.const_exact(int_ty(&ctx, 128), 1).is_err());
}

#[test]
fn test_zero_and_all_ones_are_the_width_s_own() {
    let ctx = Context::create();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let ty = ctx.i8_type();
    assert_eq!(ty.const_zero().get_zero_extended_constant(), Some(0));
    assert_eq!(
        fb.const_all_ones(ty).get_zero_extended_constant(),
        Some(255)
    );
}
