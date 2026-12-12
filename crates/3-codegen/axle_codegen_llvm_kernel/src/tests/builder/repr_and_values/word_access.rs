//! Word accesses.

use crate::tests::builder::repr_and_values::*;

#[test]
fn test_byte_swap_type_is_the_word_width_to_itself() {
    let ctx = Context::new();
    let (_m, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    for (width, _) in WORD_WIDTHS {
        let word = Repr::from(fb.int_type(width.int_bits()));
        let signature = fb.byte_swap_type(width);

        assert_eq!(signature.params(), vec![word]);
        assert_eq!(signature.returns(), Some(word));
    }
}

#[test]
fn test_word_out_of_range_states_the_span_not_a_sum() {
    for (width, bytes) in WORD_WIDTHS {
        let ctx = Context::new();
        let (module, builder, f) = buffer_fn_fixture(&ctx);
        let fb = builder.ir();
        let params = buffer_params(f);

        let cond = fb
            .word_out_of_range(params.index, params.len, width, "g")
            .expect("index and length share a width");
        fb.ret(None).expect("terminate");

        let ir = module.ir_text();
        let short_line = ir
            .lines()
            .find(|l| l.contains("icmp ult"))
            .expect("the room compare is emitted");
        assert!(
            short_line.trim_end().ends_with(&format!(", {bytes}")),
            "the room is compared against the word's byte count: {short_line}"
        );
        assert!(
            ir.contains("icmp uge i64"),
            "the index is checked first:\n{ir}"
        );
        assert!(
            ir.contains("sub i64 %2, %1"),
            "room is len - index, never index + bytes:\n{ir}"
        );
        assert!(ir.contains(" or i1 "), "both halves are joined:\n{ir}");
        assert_eq!(cond.as_int().bits(), 1);
        assert_valid!(module);
    }
}

#[test]
fn test_word_out_of_range_byte_count_takes_the_length_width() {
    let ctx = Context::new();
    let module = ctx.open_module("t");
    let builder = ctx.open_builder();
    let types = ctx.types();
    let i32t = types.int(IntBits::B32);
    let signature = FnParams::new().and(i32t).and(i32t).fn_type_void(types);
    let f = module.declare_function("f", signature, None);
    let fb = builder.ir();
    fb.position(fb.append_in(f, "entry"));
    let index = f.param(0).and_then(Value::as_int).expect("param 0");
    let len = f.param(1).and_then(Value::as_int).expect("param 1");

    fb.word_out_of_range(index, len, WordWidth::W32, "g")
        .expect("both are i32");
    fb.ret(None).expect("terminate");

    let ir = module.ir_text();
    assert!(ir.contains("icmp uge i32"), "{ir}");
    assert!(ir.contains("icmp ult i32"), "{ir}");
    assert_valid!(module);
}

#[test]
fn test_word_out_of_range_operands_of_two_widths_are_refused_before_emission() {
    let ctx = Context::new();
    let (module, builder, f) = buffer_fn_fixture(&ctx);
    let fb = builder.ir();
    let params = buffer_params(f);
    let narrow_len = ctx.types().int(IntBits::B32).const_zero();

    let outcome = fb.word_out_of_range(params.index, narrow_len, WordWidth::W32, "g");

    assert!(outcome.is_err());
    assert!(
        !module.ir_text().contains("icmp"),
        "a refusal emits nothing"
    );
}

#[test]
fn test_word_out_of_range_on_an_unpositioned_builder_is_refused() {
    let ctx = Context::new();
    let (module, _positioned, f) = buffer_fn_fixture(&ctx);
    let params = buffer_params(f);
    let detached = ctx.open_builder();

    let outcome = detached
        .ir()
        .word_out_of_range(params.index, params.len, WordWidth::W32, "g");

    assert!(outcome.is_err());
    assert!(!module.ir_text().contains("icmp"));
}

#[test]
fn test_load_word_without_swap_is_one_unaligned_load_at_the_byte_offset() {
    for (width, _) in WORD_WIDTHS {
        let ctx = Context::new();
        let (module, builder, f) = buffer_fn_fixture(&ctx);
        let fb = builder.ir();
        let params = buffer_params(f);

        let loaded = fb
            .load_word(params.base, constant_span(&ctx), width, None, "w")
            .expect("a span-covered word loads");
        fb.ret(None).expect("terminate");

        let load_text = loaded.access.text();
        assert!(
            load_text.contains(&format!("load i{}", width.bits())),
            "the load is the word's width: {load_text}"
        );
        assert!(load_text.contains("align 1"), "{load_text}");
        assert_eq!(loaded.value.bits(), width.bits());
        assert_eq!(
            loaded.value.instruction(),
            Some(loaded.access),
            "with no swap the value is the load itself"
        );
        let ir = module.ir_text();
        assert!(ir.contains("getelementptr inbounds i8, ptr"), "{ir}");
        assert!(ir.contains(&format!(", i64 {FIRST_BYTE_OFFSET}")), "{ir}");
        assert!(!ir.contains("call"), "no swap, no call:\n{ir}");
        assert_valid!(module);
    }
}

#[test]
fn test_load_word_with_swap_loads_first_and_answers_the_swapped_value() {
    let ctx = Context::new();
    let (module, builder, f) = buffer_fn_fixture(&ctx);
    let fb = builder.ir();
    let params = buffer_params(f);
    let swap = big_endian_swap(&module, &fb, WordWidth::W32);

    let loaded = fb
        .load_word(
            params.base,
            constant_span(&ctx),
            WordWidth::W32,
            Some(swap),
            "w",
        )
        .expect("a swapped word loads");
    fb.ret(None).expect("terminate");

    let answered = loaded
        .value
        .instruction()
        .expect("the value is a computation");
    assert!(answered.text().contains("call i32"), "{}", answered.text());
    assert!(loaded.access.text().contains("load i32"));
    assert_ne!(
        Some(loaded.access),
        loaded.value.instruction(),
        "the tagged access is the load, not the swap"
    );
    let ir = module.ir_text();
    let load_at = ir.find("load i32").expect("the load is emitted");
    let call_at = ir.find("call i32").expect("the swap is emitted");
    assert!(
        load_at < call_at,
        "the swap reads what the load wrote:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_load_word_a_guarded_span_addresses_its_own_first_byte() {
    let ctx = Context::new();
    let (module, builder, f) = buffer_fn_fixture(&ctx);
    let fb = builder.ir();
    let params = buffer_params(f);
    let offset = ctx
        .types()
        .int(IntBits::B64)
        .const_bits(FIRST_BYTE_OFFSET, SignFill::Zeroed);
    let span = WordSpan::guarded(InBounds::assume_static(offset, "the fixture's own claim"));

    fb.load_word(params.base, span, WordWidth::W16, None, "w")
        .expect("a guarded span loads");
    fb.ret(None).expect("terminate");

    let ir = module.ir_text();
    assert!(ir.contains(&format!(", i64 {FIRST_BYTE_OFFSET}")), "{ir}");
    assert_valid!(module);
}

#[test]
fn test_load_word_on_an_unpositioned_builder_is_refused_and_emits_no_address() {
    let ctx = Context::new();
    let (module, _positioned, f) = buffer_fn_fixture(&ctx);
    let params = buffer_params(f);
    let detached = ctx.open_builder();

    let outcome =
        detached
            .ir()
            .load_word(params.base, constant_span(&ctx), WordWidth::W32, None, "w");

    assert!(outcome.is_err());
    assert!(!module.ir_text().contains("getelementptr"));
}

#[test]
fn test_load_word_a_swap_that_answers_nothing_is_a_shape_refusal() {
    let ctx = Context::new();
    let (module, builder, f) = buffer_fn_fixture(&ctx);
    let fb = builder.ir();
    let params = buffer_params(f);
    let types = ctx.types();
    let void_swap = module.declare_function(
        SWAP_STUB,
        FnParams::new()
            .and(types.int(IntBits::B32))
            .fn_type_void(types),
        None,
    );
    let swap = WordShape {
        width: WordWidth::W32,
        order: ByteOrder::Big,
    }
    .swap(ByteOrder::Little, |_| Ok::<_, IrError>(void_swap))
    .expect("the stand-in is handed back as is")
    .expect("the orders differ");

    let err = fb
        .load_word(
            params.base,
            constant_span(&ctx),
            WordWidth::W32,
            Some(swap),
            "w",
        )
        .expect_err("a void swap yields no word");

    assert!(
        matches!(err, IrError::Shape { detail: None, .. }),
        "{err:?}"
    );
}

#[test]
fn test_load_word_a_swap_declared_at_another_width_is_refused_with_the_mismatch() {
    let ctx = Context::new();
    let (module, builder, f) = buffer_fn_fixture(&ctx);
    let fb = builder.ir();
    let params = buffer_params(f);
    let wide_swap = big_endian_swap(&module, &fb, WordWidth::W64);

    let err = fb
        .load_word(
            params.base,
            constant_span(&ctx),
            WordWidth::W32,
            Some(wide_swap),
            "w",
        )
        .expect_err("an i32 word cannot feed an i64 swap");

    assert!(
        matches!(
            err,
            IrError::Shape {
                detail: Some(_),
                ..
            }
        ),
        "{err:?}"
    );
}

#[test]
fn test_store_word_without_swap_stores_the_word_unaligned() {
    let ctx = Context::new();
    let (module, builder, f) = buffer_fn_fixture(&ctx);
    let fb = builder.ir();
    let params = buffer_params(f);
    let word = ctx
        .types()
        .int(IntBits::B32)
        .const_bits(STORED_WORD, SignFill::Zeroed);

    let store = fb
        .store_word(params.base, constant_span(&ctx), word, None, "s")
        .expect("a span-covered word stores");
    fb.ret(None).expect("terminate");

    let text = store.text();
    assert!(text.contains(&format!("store i32 {STORED_WORD}")), "{text}");
    assert!(text.contains("align 1"), "{text}");
    let ir = module.ir_text();
    assert!(ir.contains(&format!(", i64 {FIRST_BYTE_OFFSET}")), "{ir}");
    assert!(!ir.contains("call"), "no swap, no call:\n{ir}");
    assert_valid!(module);
}

#[test]
fn test_store_word_with_swap_stores_what_the_swap_answered() {
    let ctx = Context::new();
    let (module, builder, f) = buffer_fn_fixture(&ctx);
    let fb = builder.ir();
    let params = buffer_params(f);
    let swap = big_endian_swap(&module, &fb, WordWidth::W32);
    let word = ctx
        .types()
        .int(IntBits::B32)
        .const_bits(STORED_WORD, SignFill::Zeroed);

    let store = fb
        .store_word(params.base, constant_span(&ctx), word, Some(swap), "s")
        .expect("a swapped word stores");
    fb.ret(None).expect("terminate");

    let ir = module.ir_text();
    assert!(
        ir.contains(&format!("call i32 @{SWAP_STUB}(i32 {STORED_WORD})")),
        "the swap takes the word as given:\n{ir}"
    );
    assert!(
        !store.text().contains(&STORED_WORD.to_string()),
        "the store writes the swapped value, not the original: {}",
        store.text()
    );
    let call_at = ir.find("call i32").expect("the swap is emitted");
    let store_at = ir.find("store i32").expect("the store is emitted");
    assert!(call_at < store_at, "swap, then store:\n{ir}");
    assert_valid!(module);
}

#[test]
fn test_store_word_on_an_unpositioned_builder_is_refused() {
    let ctx = Context::new();
    let (module, _positioned, f) = buffer_fn_fixture(&ctx);
    let params = buffer_params(f);
    let detached = ctx.open_builder();
    let word = ctx.types().int(IntBits::B32).const_zero();

    let outcome = detached
        .ir()
        .store_word(params.base, constant_span(&ctx), word, None, "s");

    assert!(outcome.is_err());
    assert!(!module.ir_text().contains("store"));
}

#[test]
fn test_word_shape_swap_equal_orders_never_declares() {
    let declared = Cell::new(false);

    for order in [ByteOrder::Little, ByteOrder::Big] {
        let outcome = WordShape {
            width: WordWidth::W32,
            order,
        }
        .swap(order, |_| {
            declared.set(true);
            Err::<Function<'_>, ()>(())
        });

        assert!(matches!(outcome, Ok(None)));
    }
    assert!(!declared.get(), "a matching order needs no declaration");
}

#[test]
fn test_word_shape_swap_either_differing_order_declares_at_the_access_width() {
    let ctx = Context::new();
    let module = ctx.open_module("t");
    let seen = Cell::new(None);
    let orders = [
        (ByteOrder::Big, ByteOrder::Little),
        (ByteOrder::Little, ByteOrder::Big),
    ];

    for (access, native) in orders {
        seen.set(None);
        let outcome = WordShape {
            width: WordWidth::W16,
            order: access,
        }
        .swap(native, |w| {
            seen.set(Some(w));
            let signature = FnParams::new()
                .and(ctx.types().int(w.int_bits()))
                .fn_type(ctx.types().int(w.int_bits()));
            Ok::<_, IrError>(module.declare_function(SWAP_STUB, signature, None))
        });

        assert!(matches!(outcome, Ok(Some(_))), "{access:?} on {native:?}");
        assert_eq!(seen.get(), Some(WordWidth::W16));
    }
}

#[test]
fn test_word_shape_swap_propagates_the_declaration_error() {
    let outcome = WordShape {
        width: WordWidth::W64,
        order: ByteOrder::Big,
    }
    .swap(ByteOrder::Little, |_| {
        Err::<Function<'_>, &str>("declaration refused")
    });

    assert!(matches!(outcome, Err("declaration refused")));
}
