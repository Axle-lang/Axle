//! Typed constant helpers and the type-side `expect_*_type` matrix.
//!
//! Two families that spare high-level codegen the raw
//! `context.iN_type().const_bits(…)` / `.into_int_type()` spellings. The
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

use axle_common::{IntBits, IntKind};

use super::i64_fn_fixture;
use crate::builder::{
    expect_array_type, expect_float_type, expect_int_type, expect_ptr_type, expect_struct_type,
    expect_vector_type,
};
use crate::ir::{Context, IrError};
use crate::types::{array_type_of, FloatBits, IntRepr, Packing, Repr};
use crate::widths::SignFill;

/// The width a caller names is the width the constant carries, and a negative
/// value reads back as itself at that width. One test over the three narrow
/// kinds rather than three: the property is the same and `const_of_kind` is one
/// door, so a per-width copy would only be three chances to check two of them.
#[test]
fn test_const_of_kind_carries_the_named_width_and_value() {
    let ctx = Context::new();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    for (kind, value) in [
        (IntKind::I8, -1_i64),
        (IntKind::I16, -300),
        (IntKind::I32, -70000),
    ] {
        let c = fb.const_of_kind(kind, i128::from(value));
        assert_eq!(
            c.bits(),
            kind.bits(),
            "the constant is as wide as the kind names"
        );
        assert_eq!(
            c.sign_extended(),
            Some(value),
            "a negative value reads back as itself at that width"
        );
    }
}

#[test]
fn test_const_i64_carries_the_i64_width_and_value() {
    let ctx = Context::new();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let c = fb.const_i64(-9_000_000_000);
    assert_eq!(c.bits(), 64);
    assert_eq!(c.sign_extended(), Some(-9_000_000_000));
}

#[test]
fn test_const_u64_carries_the_unsigned_value() {
    let ctx = Context::new();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    // A value above i64::MAX must round-trip as unsigned, not fold to a
    // negative through a sign-extend the caller did not ask for.
    let c = fb.const_u64(0xFFFF_FFFF_FFFF_FFFF);
    assert_eq!(c.bits(), 64);
    assert_eq!(
        c.zero_extended(),
        Some(0xFFFF_FFFF_FFFF_FFFF),
        "const_u64 must preserve the unsigned bit pattern"
    );
}

#[test]
fn test_const_null_is_a_null_pointer() {
    let ctx = Context::new();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    assert!(
        fb.const_null().is_const_null(),
        "const_null must be the null pointer"
    );
}

#[test]
fn test_const_all_ones_sets_every_bit() {
    let ctx = Context::new();

    // All-ones of i8 is 0xFF unsigned (-1 two's-complement); both readings
    // must agree so a caller can mask against it whichever way it reads.
    let c = ctx.types().int(IntBits::B8).const_all_ones();
    assert_eq!(c.bits(), 8);
    assert_eq!(c.zero_extended(), Some(0xFF));
    assert_eq!(c.sign_extended(), Some(-1));
}

#[test]
fn test_const_int_of_zero_extends_when_unsigned() {
    let ctx = Context::new();

    let c = ctx
        .types()
        .int(IntBits::B32)
        .const_bits(200, SignFill::Zeroed);
    assert_eq!(c.bits(), 32);
    assert_eq!(
        c.zero_extended(),
        Some(200),
        "an unsigned build must not sign-extend the high bit"
    );
}

#[test]
fn test_const_int_of_sign_extends_when_requested() {
    let ctx = Context::new();

    // `sign_extend` is only observable when the type is wider than the 64-bit
    // `value` (for i32 the value is truncated, not extended). Into i128, the
    // top-bit-set `u64::MAX` sign-extends to all-ones (-1); zero-extend leaves
    // the high 64 bits clear, so the two differ and the sign-extended form
    // equals `const_all_ones`.
    let wide = ctx
        .types()
        .int_of_width(128)
        .expect("i128 is a legal width");
    let se = wide.const_bits(u64::MAX, SignFill::SignExtended);
    let ze = wide.const_bits(u64::MAX, SignFill::Zeroed);
    assert_ne!(
        se, ze,
        "sign_extend must fill the high 64 bits; zero_extend must not"
    );
    assert_eq!(
        se,
        wide.const_all_ones(),
        "sign-extended u64::MAX is all-ones"
    );
}

/// One type of every [`BasicTypeEnum`] kind, tagged with its kind name so a
/// failure says which arm regressed — the type-side mirror of
/// `every_basic_value_kind`.
fn every_basic_type_kind(ctx: &Context) -> Vec<(&'static str, Repr<'_>)> {
    let i64t = ctx.types().int(IntBits::B64);
    vec![
        ("int", i64t.into()),
        ("float", ctx.types().float(FloatBits::B64).into()),
        ("ptr", ctx.types().pointer().into()),
        (
            "struct",
            ctx.types()
                .struct_of(&[i64t.into()], Packing::Padded)
                .into(),
        ),
        ("array", array_type_of(i64t, 2).unwrap().into()),
        ("vector", ctx.types().vector(i64t, 4).unwrap().into()),
        // The one kind no door builds, and the reason the refusals below have
        // something to refuse: a scalable vector is a shape this back end never
        // emits, so it is adopted straight from LLVM here.
        (
            "scalable_vector",
            Repr::from(inkwell::types::BasicTypeEnum::from(scalable_vector(ctx))),
        ),
    ]
}

/// A `<vscale x 4 x i64>` — the one kind no door here builds, and the reason
/// the refusals below have something to refuse. Adopted straight from LLVM
/// because this back end never emits one.
fn scalable_vector(ctx: &Context) -> inkwell::types::ScalableVectorType<'_> {
    use crate::builder::sealed::Wraps;
    ctx.types().int(IntBits::B64).llvm().scalable_vec_type(4)
}

/// Drive one `expect_*_type` over the whole kind matrix: `$accepted` must be
/// the only kind that succeeds, every other must surface `$invariant` as a
/// `Shape` error. A macro (not a fn) because each `expect_*_type` returns a
/// different inkwell type whose lifetime is tied to the input's.
macro_rules! assert_only_type_kind_accepted {
    ($expect:path, $accepted:literal, $invariant:literal) => {{
        let ctx = Context::new();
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

/// An integer of a width a test states as a literal.
fn int_ty(ctx: &Context, bits: u32) -> IntRepr<'_> {
    ctx.types()
        .int_of_width(bits)
        .expect("LLVM holds every width these tests name")
}

/// The failure this module exists to prevent: `300` reaching an `i8`.
/// inkwell's own door answers `44` for it.
#[test]
fn test_const_exact_value_past_the_width_is_refused() {
    let ctx = Context::new();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let err = fb
        .const_exact(ctx.types().int(IntBits::B8), 300)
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
    let ctx = Context::new();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    assert!(fb.const_exact(ctx.types().int(IntBits::B8), -129).is_err());
}

/// A byte pattern and a negative are both eight-bit values. A window read
/// one way only would refuse one of them, and refusing `0xFF as i8` is
/// refusing how a byte is written.
#[test]
fn test_const_exact_both_readings_of_the_width_are_accepted() {
    let ctx = Context::new();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i8_ty = ctx.types().int(IntBits::B8);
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
    let ctx = Context::new();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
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
        let raw = ty.const_bits(value as u64, SignFill::of_signed(value));
        assert_eq!(
            minted.zero_extended(),
            raw.zero_extended(),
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
    let ctx = Context::new();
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
            ty.const_bits(value as u64, SignFill::SignExtended)
                .zero_extended(),
            ty.const_bits(value as u64, SignFill::Zeroed)
                .zero_extended(),
            "i{bits} {value}: the flag must decide nothing on a full pattern"
        );
    }
}

/// A width LLVM's `u64` door could not carry is refused rather than
/// truncated to the low 64 bits.
#[test]
fn test_const_exact_width_past_sixty_four_bits_is_refused() {
    let ctx = Context::new();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    assert!(fb.const_exact(int_ty(&ctx, 128), 1).is_err());
}

#[test]
fn test_zero_and_all_ones_are_the_width_s_own() {
    let ctx = Context::new();
    let ty = ctx.types().int(IntBits::B8);
    assert_eq!(ty.const_zero().zero_extended(), Some(0));
    assert_eq!(ty.const_all_ones().zero_extended(), Some(255));
}
