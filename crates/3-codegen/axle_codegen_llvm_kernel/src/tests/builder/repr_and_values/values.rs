//! Values.

use crate::tests::builder::repr_and_values::*;

#[test]
fn test_value_narrowing_each_kind_answers_only_its_own_door() {
    let ctx = Context::new();

    for (index, value) in one_of_each_value(&ctx).into_iter().enumerate() {
        assert_eq!(
            value_narrowings(value),
            one_hot(index),
            "{} must narrow to exactly one kind",
            value.repr()
        );
    }
}

#[test]
fn test_value_from_value_is_reflexive_and_refuses_another_kind() {
    let ctx = Context::new();
    let [int, pointer, float, ..] = one_of_each_value(&ctx);

    assert_eq!(Value::from_value(int), Some(int));
    assert!(Int::from_value(float).is_none());
    assert!(Float::from_value(int).is_none());
    assert!(Int::from_value(pointer).is_none());
    assert_eq!(Int::from_value(int), int.as_int());
}

#[test]
fn test_value_repr_of_each_kind_is_the_representation_it_was_minted_at() {
    let ctx = Context::new();
    let types = ctx.types();
    let i64t = types.int(IntBits::B64);
    let shape = types.vector(i64t, LANES).expect("an i64 lane");
    let st = types.struct_of(&[i64t.into()], Packing::Padded);

    assert_eq!(i64t.const_zero().repr(), i64t);
    assert_eq!(Value::from(i64t.const_zero()).repr(), Repr::from(i64t));
    assert_eq!(
        types.float(FloatBits::B32).const_zero().repr(),
        types.float(FloatBits::B32)
    );
    assert_eq!(shape.const_zero().repr(), shape);
    assert_eq!(st.const_zero().repr(), st);
}

#[test]
fn test_value_instruction_is_absent_for_constants_and_parameters() {
    let ctx = Context::new();
    let (_m, _b, f) = i64_fn_fixture(&ctx);
    let konst = ctx
        .types()
        .int(IntBits::B64)
        .const_bits(1, SignFill::Zeroed);
    let param = f.param(0).expect("the fixture takes one i64");

    assert!(Value::from(konst).instruction().is_none());
    assert!(konst.instruction().is_none());
    assert!(param.instruction().is_none());
}

#[test]
fn test_value_defining_load_answers_for_a_load_and_for_nothing_else() {
    let ctx = Context::new();
    let (module, builder, f) = buffer_fn_fixture(&ctx);
    let fb = builder.ir();
    let params = buffer_params(f);
    let i64t = ctx.types().int(IntBits::B64);

    let loaded = fb
        .load(i64t, params.base, "l")
        .expect("a load through the buffer");
    let sum = fb.int_add(loaded, loaded, "sum").expect("an add");
    fb.ret(None).expect("terminate");

    let found = Value::from(loaded)
        .defining_load()
        .expect("a loaded value names its load");
    assert!(found.text().contains("load i64"));
    assert_eq!(Some(found), loaded.instruction());
    assert!(Value::from(sum).defining_load().is_none());
    assert!(Value::from(params.index).defining_load().is_none());
    assert!(Value::from(i64t.const_zero()).defining_load().is_none());
    assert_valid!(module);
}

#[test]
fn test_int_defining_truncation_answers_the_wider_operand() {
    let ctx = Context::new();
    let (_m, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i1 = ctx.types().bool();
    let wide = f
        .param(0)
        .and_then(Value::as_int)
        .expect("the fixture takes one i64");

    let narrowed = fb.int_truncate(wide, i1, "bit").expect("a trunc");

    assert_eq!(narrowed.defining_truncation(), Some(wide));
}

#[test]
fn test_int_defining_truncation_refuses_an_extension_and_plain_arithmetic() {
    let ctx = Context::new();
    let (_m, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i32t = ctx.types().int(IntBits::B32);
    let i64t = ctx.types().int(IntBits::B64);
    let wide = f
        .param(0)
        .and_then(Value::as_int)
        .expect("the fixture takes one i64");
    let narrow = fb.int_truncate(wide, i32t, "n").expect("a trunc");

    let extended = fb.int_s_extend(narrow, i64t, "e").expect("a sext");
    let sum = fb.int_add(wide, wide, "s").expect("an add");

    assert!(
        extended.defining_truncation().is_none(),
        "a sext is not a truncation"
    );
    assert!(sum.defining_truncation().is_none());
}

#[test]
fn test_int_defining_truncation_refuses_a_parameter_and_a_constant() {
    let ctx = Context::new();
    let (_m, _b, f) = i64_fn_fixture(&ctx);
    let param = f
        .param(0)
        .and_then(Value::as_int)
        .expect("the fixture takes one i64");

    assert!(param.defining_truncation().is_none());
    assert!(ctx
        .types()
        .int(IntBits::B64)
        .const_zero()
        .defining_truncation()
        .is_none());
}

#[test]
fn test_int_constant_readings_past_sixty_four_bits_are_none() {
    let ctx = Context::new();
    let wide = ctx
        .types()
        .int_of_width(WIDE_WIDTH)
        .expect("i128 is a legal width")
        .const_bits(1, SignFill::Zeroed);

    assert!(wide.is_const());
    assert_eq!(wide.bits(), WIDE_WIDTH);
    assert_eq!(wide.zero_extended(), None);
    assert_eq!(wide.sign_extended(), None);
}

#[test]
fn test_int_constant_readings_of_a_runtime_value_are_none() {
    let ctx = Context::new();
    let (_m, _b, f) = i64_fn_fixture(&ctx);
    let param = f
        .param(0)
        .and_then(Value::as_int)
        .expect("the fixture takes one i64");

    assert!(!param.is_const());
    assert_eq!(param.zero_extended(), None);
    assert_eq!(param.sign_extended(), None);
}

#[test]
fn test_float_constant_of_a_runtime_value_is_none() {
    let ctx = Context::new();
    let (_m, _b, f) = double_fn_fixture(&ctx);
    let param = f
        .param(0)
        .and_then(Value::as_float)
        .expect("the fixture takes one double");

    assert!(!param.is_const());
    assert_eq!(param.constant(), None);
}

#[test]
fn test_struct_is_const_for_a_constant_and_not_for_a_call_result() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let types = ctx.types();
    let st = types.struct_of(
        &[types.int(IntBits::B64).into(), types.bool().into()],
        Packing::Padded,
    );
    let callee = module.declare_function("g", FnParams::new().fn_type(st), None);
    let fb = builder.ir();

    let site = fb
        .call(callee, &CallArgs::new(), "c")
        .expect("a struct-returning call");
    let returned = call_site_basic(site)
        .and_then(Value::as_struct)
        .expect("the call answers a struct");

    assert!(st.const_zero().is_const());
    assert!(!returned.is_const());
}

#[test]
fn test_cond_widens_to_one_bit_value_and_int_of_the_same_instruction() {
    let ctx = Context::new();
    let (_m, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let param = f
        .param(0)
        .and_then(Value::as_int)
        .expect("the fixture takes one i64");

    let cond = fb
        .int_compare(IntCmp::Eq, param, param, "same")
        .expect("a compare");

    assert_eq!(Value::from(cond).repr(), Repr::from(ctx.types().bool()));
    assert_eq!(Int::from(cond).bits(), 1);
    assert_eq!(
        Value::from(cond).instruction(),
        Int::from(cond).instruction()
    );
}
