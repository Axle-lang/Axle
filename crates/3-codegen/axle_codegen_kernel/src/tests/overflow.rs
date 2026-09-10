//! Checked-arithmetic intrinsics — the `{ iN, i1 }` declare / call / unpack
//! shape.
//!
//! The signature builder is deliberately put under LLVM's own intrinsic
//! checker: declaring against `overflow_intrinsic_type` under an
//! intrinsic's real name means `module.verify()` compares the built
//! signature with the one LLVM defines. A swapped field order
//! (`{ i1, iN }`), a wrong arity, or a bool-typed value field reddens
//! there rather than at the first overflow check that silently reads the
//! wrong field.
//!
//! The unpack path's two refusals matter just as much: a callee that
//! returns nothing, and one that returns a bare scalar, are both the shape
//! a mis-declared intrinsic has — and both would otherwise reach a
//! panicking `into_struct_value()`.

use inkwell::context::Context;
use inkwell::types::{BasicMetadataTypeEnum, BasicTypeEnum};

use super::i64_fn_fixture;
use crate::ir::{FnBuilder, IrError};

#[test]
fn test_overflow_result_type_is_the_int_paired_with_an_i1() {
    let ctx = Context::create();
    let builder = ctx.create_builder();
    let fb = FnBuilder::new(&ctx, &builder);
    let i32t = ctx.i32_type();

    let st = fb.overflow_result_type(i32t);

    let want_value: BasicTypeEnum = i32t.into();
    let want_bit: BasicTypeEnum = ctx.bool_type().into();
    assert_eq!(st.count_fields(), 2, "the result is a two-field pair");
    assert_eq!(
        st.get_field_type_at_index(0),
        Some(want_value),
        "field 0 is the wrapped value, not the bit: swapping them makes every \
         overflow check read the low bit of the result"
    );
    assert_eq!(st.get_field_type_at_index(1), Some(want_bit));
    assert!(
        !st.is_packed(),
        "the intrinsic's result struct is not packed"
    );
}

#[test]
fn test_overflow_result_type_follows_the_operand_width() {
    let ctx = Context::create();
    let builder = ctx.create_builder();
    let fb = FnBuilder::new(&ctx, &builder);

    // The bit stays i1 at every width — only the value field tracks the
    // operand, so a helper that hard-wired i64 would be caught here.
    for int_ty in [ctx.i8_type(), ctx.i32_type(), ctx.i64_type()] {
        let st = fb.overflow_result_type(int_ty);
        let want_value: BasicTypeEnum = int_ty.into();
        let want_bit: BasicTypeEnum = ctx.bool_type().into();
        assert_eq!(st.get_field_type_at_index(0), Some(want_value));
        assert_eq!(st.get_field_type_at_index(1), Some(want_bit));
    }
}

#[test]
fn test_overflow_intrinsic_type_takes_two_operands_and_returns_the_pair() {
    let ctx = Context::create();
    let builder = ctx.create_builder();
    let fb = FnBuilder::new(&ctx, &builder);
    let i32t = ctx.i32_type();

    let ft = fb.overflow_intrinsic_type(i32t);

    let want_params: Vec<BasicMetadataTypeEnum> = vec![i32t.into(), i32t.into()];
    assert_eq!(ft.count_param_types(), 2);
    assert_eq!(
        ft.get_param_types(),
        want_params,
        "both operands are the intrinsic's own int type"
    );
    assert!(!ft.is_var_arg(), "an overflow intrinsic is not variadic");
    let returned: BasicTypeEnum = fb.overflow_result_type(i32t).into();
    assert_eq!(
        ft.get_return_type(),
        Some(returned),
        "the signature must return the same pair `overflow_result_type` builds"
    );
}

#[test]
fn test_call_overflow_intrinsic_sadd_unpacks_the_value_and_the_bit() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let intrinsic = module.add_function(
        "llvm.sadd.with.overflow.i64",
        fb.overflow_intrinsic_type(i64t),
        None,
    );
    let p = f.get_nth_param(0).unwrap().into_int_value();
    let (value, overflowed) = fb
        .call_overflow_intrinsic(intrinsic, p, i64t.const_int(1, false), "c", "v", "o")
        .unwrap();

    assert_eq!(value.get_type(), i64t, "field 0 is the wrapped iN value");
    assert_eq!(
        overflowed.as_int().get_type(),
        ctx.bool_type(),
        "field 1 is the i1 overflow bit"
    );

    let widened = fb.int_z_extend(overflowed.as_int(), i64t, "w").unwrap();
    let out = fb.int_add(value, widened, "out").unwrap();
    fb.ret(Some(&out)).unwrap();

    let ir = module.print_to_string().to_string();
    assert!(
        ir.contains("@llvm.sadd.with.overflow.i64") && ir.contains("{ i64, i1 }"),
        "IR was:\n{ir}"
    );
    // The real judge: LLVM's verifier checks a named intrinsic's signature
    // against its own definition, so this proves the built type is exact.
    assert_valid!(module);
}

#[test]
fn test_call_overflow_intrinsic_umul_i32_unpacks_at_a_narrower_width() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let i32t = ctx.i32_type();
    let fb = FnBuilder::new(&ctx, &builder);

    // A second width and a second intrinsic family: the pair must not be
    // pinned to i64 or to `sadd` anywhere along the path.
    let intrinsic = module.add_function(
        "llvm.umul.with.overflow.i32",
        fb.overflow_intrinsic_type(i32t),
        None,
    );
    let p = f.get_nth_param(0).unwrap().into_int_value();
    let narrow = fb.int_truncate(p, i32t, "n").unwrap();
    let (value, overflowed) = fb
        .call_overflow_intrinsic(intrinsic, narrow, i32t.const_int(4, false), "c", "v", "o")
        .unwrap();

    assert_eq!(value.get_type(), i32t);
    assert_eq!(overflowed.as_int().get_type(), ctx.bool_type());

    let picked = fb
        .select(overflowed, i32t.const_zero(), value, "sel")
        .unwrap()
        .into_int_value();
    let out = fb.int_z_extend(picked, i64t, "w").unwrap();
    fb.ret(Some(&out)).unwrap();
    assert_valid!(module);
}

#[test]
fn test_call_overflow_intrinsic_void_callee_is_a_shape_error() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    // A void callee yields no SSA value. The "returned no value" guard is what
    // stands between a mis-declared intrinsic and a downcast on nothing.
    // A void call takes no SSA name, hence the empty call name.
    let void_fn = module.add_function(
        "not.an.overflow.intrinsic",
        ctx.void_type().fn_type(&[i64t.into(), i64t.into()], false),
        None,
    );
    let p = f.get_nth_param(0).unwrap().into_int_value();

    let r = fb.call_overflow_intrinsic(void_fn, p, p, "", "v", "o");
    assert!(matches!(
        r,
        Err(IrError::Shape {
            invariant: "overflow intrinsic returned no value",
            ..
        })
    ));
}

#[test]
fn test_call_overflow_intrinsic_scalar_result_is_a_shape_error() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    // A callee returning a bare iN — the shape of an intrinsic declared with a
    // plain signature instead of `overflow_intrinsic_type`. The struct guard
    // must catch it here, where the message names the expectation, rather than
    // at a panicking `into_struct_value()` with no diagnostic at all.
    let scalar_fn = module.add_function(
        "returns.a.bare.i64",
        i64t.fn_type(&[i64t.into(), i64t.into()], false),
        None,
    );
    let p = f.get_nth_param(0).unwrap().into_int_value();

    let r = fb.call_overflow_intrinsic(scalar_fn, p, p, "c", "v", "o");
    assert!(matches!(
        r,
        Err(IrError::Shape {
            invariant: "an overflow intrinsic returns a { iN, i1 } struct",
            ..
        })
    ));
}
