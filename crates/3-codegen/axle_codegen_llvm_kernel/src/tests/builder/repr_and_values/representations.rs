//! Representations.

use crate::tests::builder::repr_and_values::*;

#[test]
fn test_repr_narrowing_each_kind_answers_only_its_own_door() {
    let ctx = Context::new();

    for (index, repr) in one_of_each_repr(&ctx).into_iter().enumerate() {
        assert_eq!(
            repr_narrowings(repr),
            one_hot(index),
            "{repr} must narrow to exactly one kind"
        );
    }
}

#[test]
fn test_repr_widening_then_narrowing_returns_the_same_representation() {
    let ctx = Context::new();
    let types = ctx.types();
    let i32t = types.int(IntBits::B32);
    let st = types.struct_of(&[i32t.into()], Packing::Padded);
    let vector = types.vector(i32t, LANES).expect("an i32 lane");

    assert_eq!(Repr::from(i32t).as_int(), Some(i32t));
    assert_eq!(Repr::from(st).as_struct(), Some(st));
    assert_eq!(Repr::from(vector).as_vector(), Some(vector));
    assert_eq!(
        Repr::from(types.float(FloatBits::B32)).as_float(),
        Some(types.float(FloatBits::B32))
    );
    assert_eq!(
        Repr::from(types.pointer()).as_pointer(),
        Some(types.pointer())
    );
}

#[test]
fn test_repr_display_prints_the_ir_token_without_quotes() {
    let ctx = Context::new();
    let types = ctx.types();
    let i64t = types.int(IntBits::B64);
    let cases: Vec<(Repr<'_>, String)> = vec![
        (i64t.into(), "i64".to_string()),
        (types.pointer().into(), "ptr".to_string()),
        (types.float(FloatBits::B32).into(), "float".to_string()),
        (types.float(FloatBits::B64).into(), "double".to_string()),
        (
            types.vector(i64t, LANES).expect("an i64 lane").into(),
            format!("<{LANES} x i64>"),
        ),
        (
            array_type_of(i64t, u64::from(ARRAY_LEN))
                .expect("a short array")
                .into(),
            format!("[{ARRAY_LEN} x i64]"),
        ),
        (
            types
                .struct_of(&[i64t.into(), types.bool().into()], Packing::Padded)
                .into(),
            "{ i64, i1 }".to_string(),
        ),
    ];

    for (repr, expected) in cases {
        assert_eq!(repr.to_string(), expected);
    }
}

#[test]
fn test_repr_display_a_named_struct_prints_its_name() {
    let ctx = Context::new();
    let node = ctx.types().named_struct("Node");

    assert_eq!(node.to_string(), "%Node");
    assert_eq!(Repr::from(node).to_string(), "%Node");
}

#[test]
fn test_fn_repr_display_prints_the_signature() {
    let ctx = Context::new();
    let types = ctx.types();
    let signature = FnParams::new()
        .and(types.pointer())
        .and(types.int(IntBits::B32))
        .fn_type(types.int(IntBits::B64));

    assert_eq!(signature.to_string(), "i64 (ptr, i32)");
}

#[test]
fn test_fn_repr_params_and_returns_follow_the_declaration_order() {
    let ctx = Context::new();
    let types = ctx.types();
    let i32t = types.int(IntBits::B32);
    let i64t = types.int(IntBits::B64);
    let signature = FnParams::new().and(types.pointer()).and(i32t).fn_type(i64t);

    assert_eq!(
        signature.params(),
        vec![Repr::from(types.pointer()), Repr::from(i32t)]
    );
    assert_eq!(signature.returns(), Some(Repr::from(i64t)));
    assert_eq!(signature.param_count(), 2);
}

#[test]
fn test_fn_repr_void_with_no_parameters_answers_nothing() {
    let ctx = Context::new();
    let signature = FnParams::new().fn_type_void(ctx.types());

    assert_eq!(signature.returns(), None);
    assert!(signature.params().is_empty());
    assert_eq!(signature.param_count(), 0);
}

#[test]
fn test_repr_is_sized_an_opaque_struct_is_not_until_its_body_is_set() {
    let ctx = Context::new();
    let types = ctx.types();
    let node = types.named_struct("Node");

    assert!(!Repr::from(node).is_sized());
    assert!(!node.is_sized());

    node.set_body(&[Repr::from(types.int(IntBits::B64))], Packing::Padded);

    assert!(Repr::from(node).is_sized());
    assert!(node.is_sized());
}

#[test]
fn test_repr_is_sized_scalars_and_an_empty_struct_are_sized() {
    let ctx = Context::new();
    let types = ctx.types();

    assert!(Repr::from(types.int(IntBits::B8)).is_sized());
    assert!(Repr::from(types.pointer()).is_sized());
    assert!(types.struct_of(&[], Packing::Padded).is_sized());
}

#[test]
fn test_struct_repr_field_in_range_answers_and_out_of_range_is_none() {
    let ctx = Context::new();
    let types = ctx.types();
    let i8t = types.int(IntBits::B8);
    let i64t = types.int(IntBits::B64);
    let st = types.struct_of(&[i8t.into(), i64t.into()], Packing::Padded);

    assert_eq!(st.field(0), Some(Repr::from(i8t)));
    assert_eq!(st.field(1), Some(Repr::from(i64t)));
    assert_eq!(st.field_count(), 2);
    assert_eq!(st.field(2), None, "one past the last field");
    assert_eq!(st.field(u32::MAX), None);
}

#[test]
fn test_struct_repr_opaque_declares_no_field() {
    let ctx = Context::new();
    let node = ctx.types().named_struct("Node");

    assert_eq!(node.field_count(), 0);
    assert_eq!(node.field(0), None);
}

#[test]
fn test_struct_repr_packing_is_reported_as_built() {
    let ctx = Context::new();
    let types = ctx.types();
    let fields: [Repr<'_>; 2] = [
        types.int(IntBits::B8).into(),
        types.int(IntBits::B64).into(),
    ];
    let padded = types.struct_of(&fields, Packing::Padded);
    let packed = types.struct_of(&fields, Packing::Packed);

    assert!(!padded.is_packed());
    assert!(packed.is_packed());
    assert_ne!(padded, packed, "the layouts differ, so the types do");
}

#[test]
fn test_struct_repr_name_is_some_for_named_and_none_for_anonymous() {
    let ctx = Context::new();
    let types = ctx.types();

    assert_eq!(types.named_struct("Node").name().as_deref(), Some("Node"));
    assert_eq!(types.struct_of(&[], Packing::Padded).name(), None);
}

#[test]
fn test_struct_repr_set_body_closes_a_self_referential_type() {
    let ctx = Context::new();
    let types = ctx.types();
    let node = types.named_struct("Node");

    node.set_body(
        &[
            Repr::from(types.int(IntBits::B64)),
            Repr::from(types.pointer()),
        ],
        Packing::Padded,
    );

    assert_eq!(node.field_count(), 2);
    assert_eq!(node.field(1), Some(Repr::from(types.pointer())));
    assert!(!node.is_packed());
}

#[test]
fn test_struct_repr_set_body_packed_marks_the_type_packed() {
    let ctx = Context::new();
    let types = ctx.types();
    let blob = types.named_struct("Blob");

    blob.set_body(&[Repr::from(types.int(IntBits::B8))], Packing::Packed);

    assert!(blob.is_packed());
}

#[test]
fn test_types_const_struct_takes_its_shape_from_the_values() {
    let ctx = Context::new();
    let types = ctx.types();
    let i32t = types.int(IntBits::B32);
    let i64t = types.int(IntBits::B64);
    let fields = [
        Value::from(i32t.const_bits(1, SignFill::Zeroed)),
        Value::from(i64t.const_bits(2, SignFill::Zeroed)),
    ];

    let padded = types.const_struct(&fields, Packing::Padded);
    let packed = types.const_struct(&fields, Packing::Packed);

    assert!(padded.is_const());
    assert_eq!(padded.repr().field_count(), 2);
    assert_eq!(padded.repr().field(0), Some(Repr::from(i32t)));
    assert_eq!(padded.repr().field(1), Some(Repr::from(i64t)));
    assert!(!padded.repr().is_packed());
    assert!(packed.repr().is_packed());
}

#[test]
fn test_types_const_struct_with_no_fields_is_the_empty_aggregate() {
    let ctx = Context::new();

    let empty = ctx.types().const_struct(&[], Packing::Padded);

    assert_eq!(empty.repr().field_count(), 0);
    assert!(empty.is_const());
}

#[test]
fn test_struct_repr_const_fields_keeps_the_named_type() {
    let ctx = Context::new();
    let types = ctx.types();
    let i32t = types.int(IntBits::B32);
    let i64t = types.int(IntBits::B64);
    let pair = types.named_struct("Pair");
    pair.set_body(&[Repr::from(i32t), Repr::from(i64t)], Packing::Padded);

    let built = pair.const_fields(&[
        Value::from(i32t.const_bits(1, SignFill::Zeroed)),
        Value::from(i64t.const_bits(2, SignFill::Zeroed)),
    ]);

    assert_eq!(built.repr(), pair, "the value has the type it was built at");
    assert_eq!(built.repr().name().as_deref(), Some("Pair"));
    assert!(built.is_const());
}

#[test]
fn test_struct_repr_const_zero_and_undef_have_the_shape_asked_for() {
    let ctx = Context::new();
    let types = ctx.types();
    let st = types.struct_of(&[types.int(IntBits::B32).into()], Packing::Padded);

    assert_eq!(st.const_zero().repr(), st);
    assert_eq!(st.undef().repr(), st);
    assert!(st.const_zero().is_const());
}

#[test]
fn test_array_repr_len_element_and_emptiness_follow_the_type() {
    let ctx = Context::new();
    let i64t = ctx.types().int(IntBits::B64);
    let run = array_type_of(i64t, u64::from(ARRAY_LEN)).expect("a short array");
    let none = array_type_of(i64t, 0).expect("an empty array is legal");

    assert_eq!(run.len(), ARRAY_LEN);
    assert!(!run.is_empty());
    assert_eq!(run.element(), Repr::from(i64t));
    assert_eq!(none.len(), 0);
    assert!(none.is_empty());
}

#[test]
fn test_array_type_of_count_past_u32_is_refused_with_the_count() {
    let ctx = Context::new();
    let i8t = ctx.types().int(IntBits::B8);
    let too_many = u64::from(u32::MAX) + 1;

    let err = array_type_of(i8t, too_many).expect_err("LLVM counts in u32");

    assert!(
        matches!(&err, IrError::Shape { detail: Some(d), .. } if *d == format!("count {too_many}")),
        "the refusal names the count: {err:?}"
    );
    assert_eq!(
        array_type_of(i8t, u64::from(u32::MAX))
            .expect("the ceiling itself is accepted")
            .len(),
        u32::MAX
    );
}

#[test]
fn test_array_repr_const_zero_and_undef_have_the_shape_asked_for() {
    let ctx = Context::new();
    let i32t = ctx.types().int(IntBits::B32);
    let run = array_type_of(i32t, u64::from(ARRAY_LEN)).expect("a short array");

    assert_eq!(Value::from(run.const_zero()).repr().as_array(), Some(run));
    assert_eq!(Value::from(run.undef()).repr().as_array(), Some(run));
}

#[test]
fn test_types_const_array_of_constants_has_the_length_and_element() {
    let ctx = Context::new();
    let types = ctx.types();
    let i64t = types.int(IntBits::B64);
    let values: Vec<Value<'_>> = (0..u64::from(ARRAY_LEN))
        .map(|n| Value::from(i64t.const_bits(n, SignFill::Zeroed)))
        .collect();

    let folded = types
        .const_array(Repr::from(i64t), &values)
        .expect("constants of the element kind fold");
    let repr = Value::from(folded)
        .repr()
        .as_array()
        .expect("an array value");

    assert_eq!(repr.len(), ARRAY_LEN);
    assert_eq!(repr.element(), Repr::from(i64t));
}

#[test]
fn test_types_const_array_empty_run_folds_to_an_empty_array() {
    let ctx = Context::new();
    let i64t = ctx.types().int(IntBits::B64);

    let folded = ctx
        .types()
        .const_array(Repr::from(i64t), &[])
        .expect("no value is a refusal reason");

    assert!(Value::from(folded)
        .repr()
        .as_array()
        .expect("an array value")
        .is_empty());
}

#[test]
fn test_types_const_array_a_runtime_value_is_refused() {
    let ctx = Context::new();
    let (_m, _b, f) = i64_fn_fixture(&ctx);
    let types = ctx.types();
    let i64t = types.int(IntBits::B64);
    let param = f.param(0).expect("the fixture takes one i64");
    let konst = Value::from(i64t.const_bits(1, SignFill::Zeroed));

    assert!(types.const_array(Repr::from(i64t), &[param]).is_none());
    assert!(
        types
            .const_array(Repr::from(i64t), &[konst, param])
            .is_none(),
        "one runtime value among constants still refuses the fold"
    );
}

#[test]
fn test_types_const_array_a_value_of_another_kind_is_refused() {
    let ctx = Context::new();
    let types = ctx.types();
    let i64t = types.int(IntBits::B64);
    let float = Value::from(types.float(FloatBits::B64).const_value(1.0));

    assert!(types.const_array(Repr::from(i64t), &[float]).is_none());
}

#[test]
fn test_types_const_array_of_pointers_is_refused() {
    let ctx = Context::new();
    let types = ctx.types();
    let null = Value::from(types.pointer().const_null());

    assert!(types
        .const_array(Repr::from(types.pointer()), &[null])
        .is_none());
}

#[test]
fn test_types_const_array_of_records_keeps_the_record_type() {
    let ctx = Context::new();
    let types = ctx.types();
    let record = types.struct_of(&[types.int(IntBits::B32).into()], Packing::Padded);
    let entries = [
        Value::from(record.const_zero()),
        Value::from(record.const_zero()),
    ];

    let folded = types
        .const_array(Repr::from(record), &entries)
        .expect("a run of records folds");
    let repr = Value::from(folded)
        .repr()
        .as_array()
        .expect("an array value");

    assert_eq!(repr.len(), 2);
    assert_eq!(repr.element(), Repr::from(record));
}

/// An `i32` constant is not an element of an `i64` run: a fold that checked
/// the kind alone would build a malformed constant.
#[test]
fn test_types_const_array_a_narrower_integer_is_refused() {
    let ctx = Context::new();
    let types = ctx.types();
    let narrow = Value::from(types.int(IntBits::B32).const_bits(1, SignFill::Zeroed));

    assert!(
        types
            .const_array(Repr::from(types.int(IntBits::B64)), &[narrow])
            .is_none(),
        "an i32 value cannot be an element of an i64 array"
    );
}
