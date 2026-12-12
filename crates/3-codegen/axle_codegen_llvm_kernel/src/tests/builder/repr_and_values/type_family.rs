//! Widths and the type family.

use crate::tests::builder::repr_and_values::*;

#[test]
fn test_float_bits_report_their_bit_counts() {
    assert_eq!(FloatBits::B32.bits(), 32);
    assert_eq!(FloatBits::B64.bits(), 64);
}

#[test]
fn test_types_int_each_width_reports_its_own_bits() {
    let ctx = Context::new();
    let types = ctx.types();

    for bits in IntBits::ALL {
        assert_eq!(types.int(bits).bits(), bits.bits());
    }
    assert_ne!(
        types.int(IntBits::B8),
        types.int(IntBits::B16),
        "two widths are two types"
    );
}

#[test]
fn test_types_int_of_ignores_signedness_and_carries_width() {
    let ctx = Context::new();
    let types = ctx.types();

    for kind in IntKind::ALL {
        assert_eq!(types.int_of(kind).bits(), kind.bits());
        assert_eq!(
            types.int_of(kind),
            types.int(kind.width()),
            "a kind lowers to the integer of its width"
        );
    }
    assert_eq!(
        types.int_of(IntKind::I32),
        types.int_of(IntKind::U32),
        "signedness lives on the instruction, not on the type"
    );
}

#[test]
fn test_types_bool_is_the_one_bit_integer() {
    let ctx = Context::new();
    let types = ctx.types();

    assert_eq!(types.bool().bits(), 1);
    assert_eq!(
        Some(types.bool()),
        types.int_of_width(1),
        "the predicate type and the one-bit width are one type"
    );
}

#[test]
fn test_types_int_of_width_zero_is_refused() {
    let ctx = Context::new();

    assert!(ctx.types().int_of_width(0).is_none());
}

#[test]
fn test_types_int_of_width_past_the_ceiling_is_refused() {
    let ctx = Context::new();

    assert!(ctx.types().int_of_width(WIDTH_PAST_LLVM_CEILING).is_none());
}

#[test]
fn test_types_int_of_width_odd_and_wide_widths_are_exact() {
    let ctx = Context::new();
    let types = ctx.types();

    for width in [ODD_WIDTH, WIDE_WIDTH] {
        let ty = types.int_of_width(width).expect("LLVM holds this width");
        assert_eq!(ty.bits(), width);
    }
    assert_eq!(
        types.int_of_width(8),
        Some(types.int(IntBits::B8)),
        "a named width through the custom door is the interned type"
    );
}

#[test]
fn test_types_float_each_width_reads_back_through_bits() {
    let ctx = Context::new();
    let types = ctx.types();

    for width in [FloatBits::B32, FloatBits::B64] {
        assert_eq!(types.float(width).bits().expect("a minted width"), width);
    }
    assert_ne!(types.float(FloatBits::B32), types.float(FloatBits::B64));
}

#[test]
fn test_float_repr_bits_unminted_width_is_refused_with_its_name() {
    let ctx = Context::new();
    let half = FloatRepr::from(ctx.llvm().f16_type());
    let quad = FloatRepr::from(ctx.llvm().f128_type());

    for (repr, spelled) in [(half, "f16"), (quad, "f128")] {
        let err = repr.bits().expect_err("neither is f32 or f64");
        assert!(
            matches!(&err, IrError::Shape { detail: Some(d), .. } if d == spelled),
            "the refusal names the width it saw: {err:?}"
        );
    }
}

#[test]
fn test_types_vector_zero_lanes_is_refused_and_one_lane_is_built() {
    let ctx = Context::new();
    let types = ctx.types();
    let i32t = types.int(IntBits::B32);

    assert!(types.vector(i32t, 0).is_none());
    assert_eq!(
        types.vector(i32t, 1).expect("one lane is a vector").lanes(),
        1
    );
}

#[test]
fn test_types_vector_scalar_elements_keep_lanes_and_element() {
    let ctx = Context::new();
    let types = ctx.types();
    let elements: [Repr<'_>; 3] = [
        types.int(IntBits::B32).into(),
        types.float(FloatBits::B32).into(),
        types.pointer().into(),
    ];

    for element in elements {
        let vector = types.vector(element, LANES).expect("a scalar is a lane");
        assert_eq!(vector.lanes(), LANES);
        assert_eq!(vector.element(), element);
    }
}

#[test]
fn test_types_vector_aggregate_and_vector_elements_are_refused() {
    let ctx = Context::new();
    let types = ctx.types();
    let i64t = types.int(IntBits::B64);
    let aggregates: [Repr<'_>; 3] = [
        types.struct_of(&[i64t.into()], Packing::Padded).into(),
        array_type_of(i64t, u64::from(ARRAY_LEN))
            .expect("a short array")
            .into(),
        types.vector(i64t, LANES).expect("an i64 lane").into(),
    ];

    for element in aggregates {
        assert!(
            types.vector(element, LANES).is_none(),
            "{element} is not a lane"
        );
    }
}

#[test]
fn test_fn_builder_type_doors_answer_what_the_family_answers() {
    let ctx = Context::new();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let types = fb.types();
    let i32t = types.int(IntBits::B32);
    let fields: [Repr<'_>; 2] = [i32t.into(), types.pointer().into()];

    assert_eq!(fb.int_type(IntBits::B32), types.int(IntBits::B32));
    assert_eq!(fb.int_type_of(IntKind::U16), types.int_of(IntKind::U16));
    assert_eq!(fb.bool_type(), types.bool());
    assert_eq!(fb.pointer_type(), types.pointer());
    assert_eq!(fb.float_type(FloatBits::B32), types.float(FloatBits::B32));
    assert_eq!(
        fb.struct_type(&fields, Packing::Packed),
        types.struct_of(&fields, Packing::Packed)
    );
    assert_eq!(fb.vector_type(i32t, LANES), types.vector(i32t, LANES));
}
