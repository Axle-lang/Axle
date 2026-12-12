//! Functions, globals and signatures.

use crate::tests::builder::bounds_and_memory::*;

#[test]
fn test_function_param_is_none_past_the_last_declared_parameter() {
    let ctx = Context::new();
    let module = ctx.open_module("t");
    let i32t = ctx.types().int(IntBits::B32);
    let signature = FnParams::new()
        .and(ctx.types().int(IntBits::B64))
        .and(i32t)
        .and(ctx.types().pointer())
        .fn_type_void(ctx.types());
    let function = module.declare_function("three", signature, None);

    assert_eq!(function.param_count(), 3);
    assert_eq!(
        function.param(1).and_then(Value::as_int).map(Int::bits),
        Some(32),
        "the middle parameter is the i32"
    );
    assert!(function.param(2).and_then(Value::as_pointer).is_some());
    assert!(function.param(3).is_none());
}

#[test]
fn test_nth_param_past_the_end_names_the_function_the_count_and_the_index() {
    let ctx = Context::new();
    let (_module, _builder, f) = i64_fn_fixture(&ctx);

    assert!(nth_param(f, 0).is_ok());
    let (invariant, detail) =
        shape(nth_param(f, 1).expect_err("the fixture declares one parameter"));

    assert_eq!(invariant, NTH_PARAM_PAST_END);
    let detail = detail.expect("the refusal carries the mismatch");
    assert!(detail.contains("f declares 1 parameter(s)"), "{detail}");
    assert!(detail.contains("asked for index 1"), "{detail}");
}

#[test]
fn test_nth_param_refuses_an_index_that_a_u32_narrowing_would_alias_to_zero() {
    let ctx = Context::new();
    let (_module, _builder, f) = i64_fn_fixture(&ctx);
    let Ok(wrapping_index) = usize::try_from(u64::from(u32::MAX) + 1) else {
        return;
    };

    let refused = nth_param(f, wrapping_index);

    assert!(
        refused.is_err(),
        "an index past u32::MAX is no parameter, not parameter 0"
    );
}

#[test]
fn test_function_blocks_follow_layout_order_and_not_creation_order() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let entry = fb.entry_block(f).expect("the fixture has an entry");
    fb.append("a").expect("the fixture positions a function");
    let b = fb.append("b").expect("the fixture positions a function");

    b.move_after(entry)
        .expect("both blocks are in one function");

    let names: Vec<String> = f.blocks().map(Block::name).collect();
    assert_eq!(names, ["entry", "b", "a"]);
    assert_eq!(f.block_count(), 3);
}

#[test]
fn test_function_repr_answers_the_signature_it_was_declared_with() {
    let ctx = Context::new();
    let (module, _builder, f) = i64_fn_fixture(&ctx);
    let word = ctx.types().int(IntBits::B64);
    let void_fn = module.declare_function("v", FnParams::new().fn_type_void(ctx.types()), None);

    assert_eq!(f.repr().params(), vec![Repr::from(word)]);
    assert_eq!(f.repr().returns(), Some(Repr::from(word)));
    assert_eq!(f.repr().param_count(), 1);
    assert_eq!(void_fn.repr().returns(), None, "void is no representation");
    assert_eq!(void_fn.block_count(), 0, "a declaration has no blocks");
}

#[test]
fn test_function_is_unused_until_its_address_is_stored() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let target = module.declare_function("target", FnParams::new().fn_type_void(ctx.types()), None);
    let slot = fb
        .alloca_in_entry(fb.pointer_type(), "slot")
        .expect("an entry slot");
    assert!(target.is_unused(), "fixture precondition");

    fb.store(slot, target.address()).expect("store builds");

    assert!(!target.is_unused());
    assert_eq!(target.name(), "target");
    assert!(
        target.text().contains("declare void @target()"),
        "{}",
        target.text()
    );
    assert!(f.text().contains("define i64 @f(i64"), "{}", f.text());
    assert!(module.ir_text().contains("store ptr @target"));
}

#[test]
fn test_global_set_initializer_turns_a_declaration_into_a_definition() {
    let ctx = Context::new();
    let module = ctx.open_module("t");
    let word = ctx.types().int(IntBits::B64);
    let seven = word.const_bits(STORED_WORD, SignFill::Zeroed);
    let global = module.declare_global("g", word);
    assert!(global.initializer().is_none(), "fixture precondition");
    assert!(module.ir_text().contains("external global i64"));

    global.set_initializer(seven);

    assert_eq!(global.initializer(), Some(Value::from(seven)));
    let ir = module.ir_text();
    assert!(ir.contains(&format!("global i64 {STORED_WORD}")), "{ir}");
    assert!(!ir.contains("external"), "{ir}");
}

#[test]
fn test_array_type_of_accepts_the_u32_range_and_refuses_one_past_it() {
    let ctx = Context::new();
    let i8t = ctx.types().int(IntBits::B8);
    let past_u32 = u64::from(u32::MAX) + 1;

    assert!(array_type_of(i8t, 0).expect("zero fits").is_empty());
    assert_eq!(
        array_type_of(i8t, u64::from(u32::MAX))
            .expect("the widest count LLVM carries")
            .len(),
        u32::MAX
    );
    let (invariant, detail) =
        shape(array_type_of(i8t, past_u32).expect_err("one past u32::MAX would be narrowed"));
    assert_eq!(invariant, ARRAY_COUNT_PAST_U32);
    assert_eq!(detail, Some(format!("count {past_u32}")));
    assert!(array_type_of(i8t, u64::MAX).is_err());
}

#[test]
fn test_abi_fn_type_maps_each_parameter_kind_in_declaration_order() {
    let ctx = Context::new();
    let types = ctx.types();

    let signature = abi_fn_type(
        types,
        &[AbiParam::I64, AbiParam::Ptr, AbiParam::F64, AbiParam::I32],
        AbiReturn::Void,
    );

    let expected: Vec<Repr<'_>> = vec![
        types.int(IntBits::B64).into(),
        types.pointer().into(),
        types.float(FloatBits::B64).into(),
        types.int(IntBits::B32).into(),
    ];
    assert_eq!(signature.params(), expected);
    assert_eq!(signature.returns(), None);
}

#[test]
fn test_abi_fn_type_maps_each_return_kind_and_takes_no_parameters_for_an_empty_row() {
    let ctx = Context::new();
    let types = ctx.types();
    let cases: [(AbiReturn, Option<Repr<'_>>); 5] = [
        (AbiReturn::Void, None),
        (AbiReturn::Ptr, Some(types.pointer().into())),
        (AbiReturn::I32, Some(types.int(IntBits::B32).into())),
        (AbiReturn::I64, Some(types.int(IntBits::B64).into())),
        (AbiReturn::Bool, Some(types.bool().into())),
    ];

    for (ret, expected) in cases {
        let signature = abi_fn_type(types, &[], ret);

        assert_eq!(signature.returns(), expected, "{ret:?}");
        assert_eq!(signature.param_count(), 0);
    }
}

#[test]
fn test_shaped_fn_type_derives_parameters_from_the_arguments_and_returns_a_handle() {
    let ctx = Context::new();
    let types = ctx.types();
    let args = CallArgs::new()
        .and(types.int(IntBits::B64).const_zero())
        .and(types.pointer().const_null());

    let signature = args
        .shaped_fn_type(types, ShapedReturn::Handle)
        .expect("the parameter types derive from the arguments");

    assert_eq!(
        signature.params(),
        vec![
            Repr::from(types.int(IntBits::B64)),
            Repr::from(types.pointer())
        ]
    );
    assert_eq!(signature.returns(), Some(Repr::from(types.pointer())));
}

#[test]
fn test_shaped_fn_type_word_pair_returns_two_unpacked_words() {
    let ctx = Context::new();
    let types = ctx.types();
    let word = Repr::from(types.int(IntBits::B64));

    let signature = CallArgs::new()
        .shaped_fn_type(types, ShapedReturn::WordPair)
        .expect("no arguments derive no parameters");

    let pair = signature
        .returns()
        .and_then(Repr::as_struct)
        .expect("a register pair is an aggregate");
    assert_eq!(pair.field_count(), 2);
    assert_eq!(pair.field(0), Some(word));
    assert_eq!(pair.field(1), Some(word));
    assert!(!pair.is_packed(), "the pair travels at its natural layout");
    assert!(signature.params().is_empty());
}
