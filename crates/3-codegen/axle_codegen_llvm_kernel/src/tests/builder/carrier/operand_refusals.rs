//! Refusals of ill-typed operands. An operation handed two operands of different
//! widths, or a value the surrounding instruction does not take, answers a typed
//! refusal and emits nothing.
//!
//! Most tests here are red on the current builder: it emits the malformed
//! instruction and leaves `verify()` to find it later. The expectation is the
//! refusal the builder's guard promises, and a refusal changes nothing, so the
//! module text is compared before and after the attempt. The one green test
//! guards a refusal that already holds.

use axle_common::IntBits;

use crate::calls::{CallArgs, FnParams};
use crate::compare::{FloatCmp, IntCmp, OrderRel, Signedness};
use crate::ir::{Context, Function, Int, IrError, IrResult};
use crate::module::Module;
use crate::tests::i64_fn_fixture;
use crate::types::FloatBits;
use crate::widths::SignFill;

/// The fixture's `i64` parameter as an integer operand.
fn i64_param(f: Function<'_>) -> Int<'_> {
    f.param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .expect("the parameter is an integer")
}

/// `attempt` is refused, and the module reads as it did before the attempt.
fn assert_refused<T>(module: &Module<'_>, before: &str, attempt: IrResult<T>, what: &str) {
    assert!(
        attempt.is_err(),
        "{what} must be refused with a typed error"
    );
    assert_eq!(
        module.ir_text(),
        before,
        "a refused {what} must leave the module as it was"
    );
}

#[test]
fn test_int_add_of_i32_and_i64_is_refused_without_emission() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();
    let wide = i64_param(f);
    let narrow = fb.const_bits(i32t, 1, SignFill::Zeroed);

    let before = module.ir_text();
    assert_refused(
        &module,
        &before,
        fb.int_add(wide, narrow, "sum"),
        "an add of an i32 to an i64",
    );
}

#[test]
fn test_xor_of_i32_and_i64_is_refused_without_emission() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();
    let wide = i64_param(f);
    let narrow = fb.const_bits(i32t, 1, SignFill::Zeroed);

    let before = module.ir_text();
    assert_refused(
        &module,
        &before,
        fb.xor(wide, narrow, "x"),
        "a xor of an i32 with an i64",
    );
}

#[test]
fn test_signed_div_of_i32_and_i64_is_refused_without_emission() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();
    let wide = i64_param(f);
    let narrow = fb.const_bits(i32t, 1, SignFill::Zeroed);

    let before = module.ir_text();
    assert_refused(
        &module,
        &before,
        fb.int_signed_div(wide, narrow, "q"),
        "a signed division of an i64 by an i32",
    );
}

#[test]
fn test_int_compare_of_i32_and_i64_is_refused_without_emission() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();
    let wide = i64_param(f);
    let narrow = fb.const_bits(i32t, 1, SignFill::Zeroed);

    let before = module.ir_text();
    assert_refused(
        &module,
        &before,
        fb.int_compare(IntCmp::signed(OrderRel::Lt), wide, narrow, "lt"),
        "an ordering of an i64 against an i32",
    );
}

#[test]
fn test_right_shift_of_i64_by_i32_is_refused_without_emission() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();
    let wide = i64_param(f);
    let narrow = fb.const_bits(i32t, 1, SignFill::Zeroed);

    let before = module.ir_text();
    assert_refused(
        &module,
        &before,
        fb.right_shift(wide, narrow, Signedness::Unsigned, "shr"),
        "a logical shift of an i64 by an i32 count",
    );
}

#[test]
fn test_select_between_an_i32_and_an_i64_arm_is_refused_without_emission() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let wide = i64_param(f);
    // A predicate on the parameter, so the select is not folded away.
    let cond = fb
        .int_compare(IntCmp::Eq, wide, wide, "same")
        .expect("comparing two i64 values builds");
    let narrow = fb.const_bits(i32t, 1, SignFill::Zeroed);
    let other = fb.const_bits(i64t, 2, SignFill::Zeroed);

    let before = module.ir_text();
    assert_refused(
        &module,
        &before,
        fb.select(cond, narrow, other, "pick"),
        "a select whose arms are an i32 and an i64",
    );
}

#[test]
fn test_int_z_extend_to_a_narrower_type_is_refused_without_emission() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();
    let wide = i64_param(f);

    let before = module.ir_text();
    assert_refused(
        &module,
        &before,
        fb.int_z_extend(wide, i32t, "z"),
        "a zero-extension of an i64 to an i32",
    );
}

#[test]
fn test_int_s_extend_to_a_narrower_type_is_refused_without_emission() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();
    let wide = i64_param(f);

    let before = module.ir_text();
    assert_refused(
        &module,
        &before,
        fb.int_s_extend(wide, i32t, "s"),
        "a sign-extension of an i64 to an i32",
    );
}

#[test]
fn test_int_truncate_to_a_wider_type_is_refused_without_emission() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i128t = ctx.types().int_of_width(128).expect("LLVM carries i128");
    let fb = builder.ir();
    let wide = i64_param(f);

    let before = module.ir_text();
    assert_refused(
        &module,
        &before,
        fb.int_truncate(wide, i128t, "t"),
        "a truncation of an i64 to an i128",
    );
}

#[test]
fn test_int_widen_to_a_narrower_type_is_refused_without_emission() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();
    let wide = i64_param(f);

    let before = module.ir_text();
    assert_refused(
        &module,
        &before,
        fb.int_widen(wide, i32t, Signedness::Signed, "w"),
        "a widening of an i64 to an i32",
    );
}

#[test]
fn test_vector_compares_of_different_lane_counts_are_refused_without_emission() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let types = ctx.types();
    let fb = builder.ir();
    let f32t = types.float(FloatBits::B32);
    let i32t = types.int(IntBits::B32);
    let four_floats = types.vector(f32t, 4).expect("float lanes").const_zero();
    let eight_floats = types.vector(f32t, 8).expect("float lanes").const_zero();
    let four_ints = types.vector(i32t, 4).expect("i32 lanes").const_zero();
    let eight_ints = types.vector(i32t, 8).expect("i32 lanes").const_zero();

    let before = module.ir_text();
    assert_refused(
        &module,
        &before,
        fb.vector_float_compare(FloatCmp::Lt, four_floats, eight_floats, "m"),
        "a float compare of four lanes against eight",
    );
    assert_refused(
        &module,
        &before,
        fb.vector_int_compare(IntCmp::Eq, four_ints, eight_ints, "m"),
        "an int compare of four lanes against eight",
    );
}

#[test]
fn test_float_add_of_different_lane_counts_is_refused_without_emission() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let types = ctx.types();
    let fb = builder.ir();
    let f32t = types.float(FloatBits::B32);
    let four = types.vector(f32t, 4).expect("float lanes").const_zero();
    let eight = types.vector(f32t, 8).expect("float lanes").const_zero();

    let before = module.ir_text();
    assert_refused(
        &module,
        &before,
        fb.float_add(four, eight, "sum"),
        "a float add of four lanes to eight",
    );
}

#[test]
fn test_switch_with_a_case_of_another_width_is_refused_without_emission() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();
    let value = i64_param(f);
    let done = fb.append("done").expect("the fixture positions a function");
    let case_block = fb.append("case").expect("the fixture positions a function");
    let narrow_tag = fb.const_bits(i32t, 1, SignFill::Zeroed);

    let before = module.ir_text();
    assert_refused(
        &module,
        &before,
        fb.switch(value, done, &[(narrow_tag, case_block)]),
        "a switch on an i64 with an i32 case",
    );
}

#[test]
fn test_insert_element_of_an_i64_into_an_i32_lane_is_refused_without_emission() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();
    let lanes = ctx
        .types()
        .vector(i32t, 4)
        .expect("i32 has lanes")
        .const_zero();
    let wide = i64_param(f);
    let index = fb.const_bits(i32t, 0, SignFill::Zeroed);

    let before = module.ir_text();
    assert_refused(
        &module,
        &before,
        fb.insert_element(lanes, wide, index, "v"),
        "an i64 written into a lane of i32",
    );
}

#[test]
fn test_ret_of_an_i32_from_an_i64_function_is_refused_without_emission() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();
    let narrow = fb.const_bits(i32t, 1, SignFill::Zeroed);

    let before = module.ir_text();
    assert_refused(
        &module,
        &before,
        fb.ret(Some(narrow.into())),
        "a return of an i32 from an i64 function",
    );
}

#[test]
fn test_void_ret_from_an_i64_function_is_refused_without_emission() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let before = module.ir_text();
    assert_refused(
        &module,
        &before,
        fb.ret(None),
        "a void return from an i64 function",
    );
}

#[test]
fn test_call_passing_one_argument_to_two_parameters_is_refused_without_emission() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let two_params = FnParams::new().and(i64t).and(i64t).fn_type(i64t);
    let callee = module.declare_function("two_args", two_params, None);
    let args = CallArgs::new().and(i64_param(f));

    let before = module.ir_text();
    assert_refused(
        &module,
        &before,
        fb.call(callee, &args, "r"),
        "a call passing one argument to a two-parameter function",
    );
}

#[test]
fn test_call_passing_an_i32_to_an_i64_parameter_is_refused_without_emission() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let one_param = FnParams::new().and(i64t).fn_type(i64t);
    let callee = module.declare_function("one_arg", one_param, None);
    let narrow = fb.const_bits(i32t, 1, SignFill::Zeroed);
    let args = CallArgs::new().and(narrow);

    let before = module.ir_text();
    assert_refused(
        &module,
        &before,
        fb.call(callee, &args, "r"),
        "a call passing an i32 to an i64 parameter",
    );
}

#[test]
fn test_store_at_an_i32_into_an_f32_slot_is_refused_as_an_illegal_argument() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();
    let slot = fb
        .slot_in_entry(ctx.types().float(FloatBits::B32), "s")
        .expect("an entry slot");
    let bits = fb.const_bits(i32t, 0, SignFill::Zeroed);

    // Same width, different kind: a width-only comparison would let it through.
    let before = module.ir_text();
    let attempt = fb.store_at(slot, bits);
    assert!(
        matches!(attempt, Err(IrError::IllegalArgument { .. })),
        "an i32 is not what an f32 slot holds"
    );
    assert_eq!(module.ir_text(), before, "the refused store emits nothing");
}

#[test]
fn test_vector_of_zero_lanes_is_refused_as_no_type() {
    let ctx = Context::new();
    let i32t = ctx.types().int(IntBits::B32);

    // LLVM has no vector with no lanes; the door answers `None` rather than a
    // type the verifier rejects later.
    assert!(
        ctx.types().vector(i32t, 0).is_none(),
        "a vector with no lanes is not a type"
    );
}
