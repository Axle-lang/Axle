//! Constants each kind mints.

use crate::tests::builder::repr_and_values::*;

#[test]
fn test_int_repr_const_bits_truncates_to_the_width() {
    let ctx = Context::new();
    let i8t = ctx.types().int(IntBits::B8);
    let past_the_width: u64 = 300;
    let wrapped: u64 = 44;

    let c = i8t.const_bits(past_the_width, SignFill::Zeroed);

    assert_eq!(c.bits(), 8);
    assert_eq!(c.zero_extended(), Some(wrapped));
}

#[test]
fn test_int_repr_const_bits_reads_a_high_bit_both_ways() {
    let ctx = Context::new();
    let i8t = ctx.types().int(IntBits::B8);
    let top_bit: u64 = 0x80;

    let c = i8t.const_bits(top_bit, SignFill::Zeroed);

    assert_eq!(c.zero_extended(), Some(top_bit));
    assert_eq!(c.sign_extended(), Some(-128));
}

#[test]
fn test_int_repr_const_zero_and_all_ones_hold_at_every_width() {
    let ctx = Context::new();
    let types = ctx.types();

    for bits in IntBits::ALL {
        let ty = types.int(bits);
        assert_eq!(ty.const_zero().zero_extended(), Some(0));
        assert_eq!(ty.const_all_ones().sign_extended(), Some(-1));
    }
    assert_eq!(
        types.bool().const_all_ones().zero_extended(),
        Some(1),
        "the one-bit all-ones is true"
    );
}

#[test]
fn test_float_repr_const_value_rounds_to_the_width() {
    let ctx = Context::new();
    let types = ctx.types();
    let tenth: f64 = 0.1;
    let tenth_as_single: f32 = 0.1;

    let single = types.float(FloatBits::B32).const_value(tenth);
    let double = types.float(FloatBits::B64).const_value(2.5);

    assert_eq!(
        single.constant(),
        Some(f64::from(tenth_as_single)),
        "a single-precision constant holds the single-precision rounding"
    );
    assert_eq!(double.constant(), Some(2.5));
    assert_eq!(
        single.repr().bits().expect("a minted width"),
        FloatBits::B32
    );
    assert!(single.is_const());
}

#[test]
fn test_float_repr_const_zero_reads_back_as_zero() {
    let ctx = Context::new();

    for width in [FloatBits::B32, FloatBits::B64] {
        let zero = ctx.types().float(width).const_zero();
        assert_eq!(zero.constant(), Some(0.0));
    }
}

#[test]
fn test_pointer_repr_const_null_is_a_pointer_no_instruction_made() {
    let ctx = Context::new();
    let types = ctx.types();

    let null = types.pointer().const_null();

    assert_eq!(Value::from(null).repr(), Repr::from(types.pointer()));
    assert!(null.instruction().is_none());
}

#[test]
fn test_vector_repr_splat_fills_every_lane() {
    let ctx = Context::new();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i32t = ctx.types().int(IntBits::B32);
    let shape = ctx.types().vector(i32t, LANES).expect("an i32 lane");

    let splat = shape.splat(i32t.const_bits(SPLAT_VALUE, SignFill::Zeroed));

    assert_eq!(splat.repr(), shape);
    for lane in 0..LANES {
        let index = i32t.const_bits(u64::from(lane), SignFill::Zeroed);
        let read = fb
            .extract_element(splat, index, "lane")
            .expect("a constant lane reads")
            .as_int()
            .expect("an integer lane");
        assert_eq!(read.zero_extended(), Some(SPLAT_VALUE), "lane {lane}");
    }
}

#[test]
fn test_vector_repr_const_lanes_keeps_lane_order() {
    let ctx = Context::new();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i32t = ctx.types().int(IntBits::B32);
    let shape = ctx.types().vector(i32t, LANES).expect("an i32 lane");
    let picks: Vec<u64> = (0..u64::from(LANES)).map(|n| n * 10 + 1).collect();
    let lanes: Vec<Int<'_>> = picks
        .iter()
        .map(|p| i32t.const_bits(*p, SignFill::Zeroed))
        .collect();

    let built = shape
        .try_const_lanes(&lanes)
        .expect("exactly one value per lane");

    for (lane, expected) in picks.iter().enumerate() {
        let index = i32t.const_bits(lane as u64, SignFill::Zeroed);
        let read = fb
            .extract_element(built, index, "lane")
            .expect("a constant lane reads")
            .as_int()
            .expect("an integer lane");
        assert_eq!(read.zero_extended(), Some(*expected), "lane {lane}");
    }
}

#[test]
fn test_vector_repr_const_lanes_a_wrong_count_is_refused() {
    let ctx = Context::new();
    let i32t = ctx.types().int(IntBits::B32);
    let shape = ctx.types().vector(i32t, LANES).expect("an i32 lane");
    let lane = i32t.const_zero();
    let one_short = vec![lane; LANES as usize - 1];
    let one_over = vec![lane; LANES as usize + 1];

    assert!(shape.try_const_lanes(&one_short).is_err());
    assert!(shape.try_const_lanes(&one_over).is_err());
    assert!(shape.try_const_lanes(&[]).is_err());
}

#[test]
fn test_vector_repr_const_zero_and_undef_have_the_shape_asked_for() {
    let ctx = Context::new();
    let i32t = ctx.types().int(IntBits::B32);
    let shape = ctx.types().vector(i32t, LANES).expect("an i32 lane");

    assert_eq!(shape.const_zero().repr(), shape);
    assert_eq!(shape.undef().repr(), shape);
    assert_eq!(shape.lanes(), LANES);
    assert_eq!(shape.element(), Repr::from(i32t));
}

/// Whether `attempt` is a structural refusal.
fn is_shape_refusal<T>(attempt: &Result<T, IrError>) -> bool {
    matches!(attempt, Err(IrError::Shape { .. }))
}

#[test]
fn test_vector_repr_try_splat_refuses_a_lane_of_another_width() {
    let ctx = Context::new();
    let i32t = ctx.types().int(IntBits::B32);
    let i64t = ctx.types().int(IntBits::B64);
    let shape = ctx.types().vector(i64t, LANES).expect("an i64 lane");

    let wrong_width = shape.try_splat(i32t.const_bits(SPLAT_VALUE, SignFill::Zeroed));
    let right_width = shape.try_splat(i64t.const_bits(SPLAT_VALUE, SignFill::Zeroed));

    assert!(is_shape_refusal(&wrong_width), "{wrong_width:?}");
    assert_eq!(
        right_width
            .expect("an i64 constant fills an i64 lane")
            .repr(),
        shape
    );
}

#[test]
fn test_vector_repr_try_splat_refuses_a_lane_known_only_at_run_time() {
    let ctx = Context::new();
    let (_m, _builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let shape = ctx.types().vector(i64t, LANES).expect("an i64 lane");
    let runtime = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .expect("an integer parameter");
    assert!(!runtime.is_const());

    assert!(is_shape_refusal(&shape.try_splat(runtime)));
}

#[test]
fn test_vector_repr_try_const_lanes_refuses_a_wrong_count_and_a_wrong_width() {
    let ctx = Context::new();
    let i32t = ctx.types().int(IntBits::B32);
    let i64t = ctx.types().int(IntBits::B64);
    let shape = ctx.types().vector(i32t, LANES).expect("an i32 lane");
    let fits = vec![i32t.const_zero(); LANES as usize];
    let too_few = vec![i32t.const_zero(); LANES as usize - 1];
    let mut one_wide = fits.clone();
    one_wide[1] = i64t.const_zero();

    assert!(shape.try_const_lanes(&fits).is_ok());
    assert!(is_shape_refusal(&shape.try_const_lanes(&too_few)));
    assert!(is_shape_refusal(&shape.try_const_lanes(&one_wide)));
}

#[test]
fn test_struct_repr_try_const_fields_refuses_a_wrong_arity_type_and_opaque_struct() {
    let ctx = Context::new();
    let types = ctx.types();
    let i32t = types.int(IntBits::B32);
    let i64t = types.int(IntBits::B64);
    let pair = types.struct_of(&[i32t.into(), i64t.into()], Packing::Padded);
    let a = Value::from(i32t.const_bits(1, SignFill::Zeroed));
    let b = Value::from(i64t.const_bits(2, SignFill::Zeroed));
    let opaque = types.named_struct("Opaque");

    assert!(pair.try_const_fields(&[a, b]).is_ok());
    assert!(is_shape_refusal(&pair.try_const_fields(&[])));
    assert!(is_shape_refusal(&pair.try_const_fields(&[a])));
    assert!(is_shape_refusal(&pair.try_const_fields(&[b, a])));
    assert!(is_shape_refusal(&opaque.try_const_fields(&[])));
}

#[test]
fn test_struct_repr_try_const_fields_refuses_a_field_known_only_at_run_time() {
    let ctx = Context::new();
    let (_m, _builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let one = ctx.types().struct_of(&[i64t.into()], Packing::Padded);
    let runtime = f.param(0).expect("the fixture takes one i64");

    assert!(is_shape_refusal(&one.try_const_fields(&[runtime])));
}
