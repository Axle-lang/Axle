//! Typed addresses.

use crate::tests::builder::bounds_and_memory::*;

#[test]
fn test_store_at_refusal_names_the_held_type_before_the_supplied_one() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let i32t = ctx.types().int(IntBits::B32);
    let slot = fb.slot_in_entry(i64t, "s").expect("an entry slot");
    let before = module.ir_text();

    let (what, got) = illegal_argument(
        fb.store_at(slot, i32t.const_zero())
            .expect_err("an i32 is not what an i64 slot holds"),
    );

    assert_eq!(what, STORE_AT_TYPE);
    assert!(got.starts_with("the address holds"), "got: {got}");
    let held = got.find("i64").expect("the held type is named");
    let supplied = got.find("i32").expect("the supplied type is named");
    assert!(held < supplied, "the held type comes first: {got}");
    assert_eq!(module.ir_text(), before, "the refused store emits nothing");
}

#[test]
fn test_store_at_a_byte_into_a_bool_slot_is_refused_and_a_bool_is_accepted() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let flag = fb
        .slot_in_entry(ctx.types().bool(), "flag")
        .expect("an entry slot");
    let byte = ctx.types().int(IntBits::B8).const_zero();
    let before = module.ir_text();

    let refused = fb.store_at(flag, byte);

    assert!(matches!(
        refused,
        Err(IrError::IllegalArgument {
            what: STORE_AT_TYPE,
            ..
        })
    ));
    assert_eq!(module.ir_text(), before);
    assert!(
        fb.store_at(flag, fb.const_bool(true).as_int()).is_ok(),
        "the refusal is the width, not the slot"
    );
}

#[test]
fn test_store_field_writes_the_field_it_names_and_only_that_one() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i32t = ctx.types().int(IntBits::B32);
    let i64t = ctx.types().int(IntBits::B64);
    let record = ctx
        .types()
        .struct_of(&[i32t.into(), i64t.into()], Packing::Padded);
    let base = fb.alloca_in_entry(record, "rec").expect("an entry slot");

    fb.store_field(
        record,
        base,
        1,
        i64t.const_bits(STORED_WORD, SignFill::Zeroed),
        "fld",
    )
    .expect("an i64 into the i64 field");
    fb.ret(Some(i64_param(f).into())).expect("ret builds");

    let ir = module.ir_text();
    assert!(ir.contains("%fld = getelementptr"), "{ir}");
    assert!(ir.contains("i32 0, i32 1"), "field 1 is addressed:\n{ir}");
    assert!(
        ir.contains(&format!("store i64 {STORED_WORD}, ptr %fld")),
        "the store goes through the field address:\n{ir}"
    );
    assert!(!ir.contains("store i32"), "field 0 is untouched:\n{ir}");
    assert_valid!(module);
}

#[test]
fn test_store_field_refuses_a_value_that_is_not_the_field_type() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i32t = ctx.types().int(IntBits::B32);
    let i64t = ctx.types().int(IntBits::B64);
    let record = ctx
        .types()
        .struct_of(&[i32t.into(), i64t.into()], Packing::Padded);
    let base = fb.alloca_in_entry(record, "rec").expect("an entry slot");

    let (what, _got) = illegal_argument(
        fb.store_field(record, base, 1, i32t.const_zero(), "fld")
            .expect_err("field 1 holds an i64, not an i32"),
    );

    assert_eq!(what, STORE_AT_TYPE);
}

#[test]
fn test_store_field_refuses_an_index_past_the_last_field_naming_it() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let record = ctx.types().struct_of(&[i64t.into()], Packing::Padded);
    let base = fb.alloca_in_entry(record, "rec").expect("an entry slot");
    let past_end: u32 = 1;

    let (what, got) = illegal_argument(
        fb.store_field(record, base, past_end, i64t.const_zero(), "fld")
            .expect_err("a one-field struct has no field 1"),
    );

    assert_eq!(what, STRUCT_GEP_INDEX);
    assert_eq!(got, past_end.to_string());
}

#[test]
fn test_store_field_refused_for_a_wrong_value_leaves_the_module_unchanged() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i32t = ctx.types().int(IntBits::B32);
    let i64t = ctx.types().int(IntBits::B64);
    let record = ctx.types().struct_of(&[i64t.into()], Packing::Padded);
    let base = fb.alloca_in_entry(record, "rec").expect("an entry slot");
    let before = module.ir_text();

    let refused = fb.store_field(record, base, 0, i32t.const_zero(), "fld");

    assert!(refused.is_err());
    assert_eq!(
        module.ir_text(),
        before,
        "a refusal changes nothing: no address is computed for a store that never happens"
    );
}

#[test]
fn test_struct_gep_into_an_opaque_struct_is_refused_as_a_missing_field() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let opaque = ctx.types().named_struct("Opaque");
    let base = fb
        .alloca_in_entry(ctx.types().int(IntBits::B64), "base")
        .expect("an entry slot");
    let before = module.ir_text();

    let (what, got) = illegal_argument(
        fb.struct_gep(opaque, base, 0, "field")
            .expect_err("an opaque struct declares no field"),
    );

    assert_eq!(what, STRUCT_GEP_INDEX);
    assert_eq!(got, "0");
    assert_eq!(module.ir_text(), before);
}

#[test]
fn test_struct_gep_over_a_scalar_pointee_is_refused_naming_the_gep() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let base = fb.alloca_in_entry(i64t, "base").expect("an entry slot");

    let (what, got) = illegal_argument(
        fb.struct_gep(i64t, base, 0, "named")
            .expect_err("an integer has no fields"),
    );

    assert_eq!(what, STRUCT_GEP_POINTEE);
    assert_eq!(got, "named");
}

#[test]
fn test_load_int_at_an_address_holding_a_pointer_is_refused_before_loading() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let slot = fb
        .slot_in_entry(fb.pointer_type(), "p")
        .expect("an entry slot");
    let before = module.ir_text();

    let (invariant, detail) = shape(
        fb.load_int_at(slot, "v")
            .expect_err("a pointer slot answers no integer"),
    );

    assert_eq!(invariant, LOAD_INT_REFUSED);
    assert!(detail.is_none());
    assert_eq!(
        module.ir_text(),
        before,
        "no load was emitted to be downcast"
    );
}

#[test]
fn test_load_ptr_at_an_address_holding_an_integer_is_refused_before_loading() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let slot = fb
        .slot_in_entry(ctx.types().int(IntBits::B64), "n")
        .expect("an entry slot");
    let before = module.ir_text();

    let (invariant, _detail) = shape(
        fb.load_ptr_at(slot, "v")
            .expect_err("an integer slot answers no pointer"),
    );

    assert_eq!(invariant, LOAD_PTR_REFUSED);
    assert_eq!(module.ir_text(), before);
}

#[test]
fn test_alloca_in_entry_lands_before_the_terminator_of_a_finished_entry_block() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let word = ctx.types().int(IntBits::B64);
    let entry = fb.entry_block(f).expect("the fixture has an entry");
    fb.ret(Some(word.const_zero().into())).expect("ret builds");

    let late = fb
        .alloca_in_entry(word, "late")
        .expect("a slot is written before the terminator, not after it");

    assert_eq!(
        entry.first_instruction(),
        late.instruction(),
        "the slot is the entry block's first instruction"
    );
    assert!(fb.is_terminated(), "the caller's position is untouched");
    assert_valid!(module);
}
