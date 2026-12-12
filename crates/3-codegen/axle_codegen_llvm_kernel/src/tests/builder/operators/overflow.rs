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

use axle_common::IntBits;

use crate::calls::FnParams;
use crate::ir::{Context, IrError, Value};
use crate::tests::i64_fn_fixture;
use crate::types::Repr;
use crate::widths::SignFill;

#[test]
fn test_overflow_result_type_is_the_int_paired_with_an_i1() {
    let ctx = Context::new();
    let builder = ctx.open_builder();
    let fb = builder.ir();
    let i32t = ctx.types().int(IntBits::B32);

    let st = fb.overflow_result_type(i32t);

    let want_value: Repr = i32t.into();
    let want_bit: Repr = ctx.types().bool().into();
    assert_eq!(st.field_count(), 2, "the result is a two-field pair");
    assert_eq!(
        st.field(0),
        Some(want_value),
        "field 0 is the wrapped value, not the bit: swapping them makes every \
         overflow check read the low bit of the result"
    );
    assert_eq!(st.field(1), Some(want_bit));
    assert!(
        !st.is_packed(),
        "the intrinsic's result struct is not packed"
    );
}

#[test]
fn test_overflow_result_type_follows_the_operand_width() {
    let ctx = Context::new();
    let builder = ctx.open_builder();
    let fb = builder.ir();

    // The bit stays i1 at every width — only the value field tracks the
    // operand, so a helper that hard-wired i64 would be caught here.
    for int_ty in [
        ctx.types().int(IntBits::B8),
        ctx.types().int(IntBits::B32),
        ctx.types().int(IntBits::B64),
    ] {
        let st = fb.overflow_result_type(int_ty);
        let want_value: Repr = int_ty.into();
        let want_bit: Repr = ctx.types().bool().into();
        assert_eq!(st.field(0), Some(want_value));
        assert_eq!(st.field(1), Some(want_bit));
    }
}

#[test]
fn test_overflow_intrinsic_type_takes_two_operands_and_returns_the_pair() {
    let ctx = Context::new();
    let builder = ctx.open_builder();
    let fb = builder.ir();
    let i32t = ctx.types().int(IntBits::B32);

    let ft = fb.overflow_intrinsic_type(i32t);

    let want_params: Vec<Repr> = vec![i32t.into(), i32t.into()];
    assert_eq!(ft.param_count(), 2);
    assert_eq!(
        ft.params(),
        want_params,
        "both operands are the intrinsic's own int type"
    );
    let returned: Repr = fb.overflow_result_type(i32t).into();
    assert_eq!(
        ft.returns(),
        Some(returned),
        "the signature must return the same pair `overflow_result_type` builds"
    );
}

#[test]
fn test_call_overflow_intrinsic_sadd_unpacks_the_value_and_the_bit() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let intrinsic = module.declare_function(
        "llvm.sadd.with.overflow.i64",
        fb.overflow_intrinsic_type(i64t),
        None,
    );
    let p = f.param(0).and_then(Value::as_int).unwrap();
    let (value, overflowed) = fb
        .call_overflow_intrinsic(
            intrinsic,
            p,
            i64t.const_bits(1, SignFill::Zeroed),
            "c",
            "v",
            "o",
        )
        .unwrap();

    assert_eq!(value.repr(), i64t, "field 0 is the wrapped iN value");
    assert_eq!(
        overflowed.as_int().repr(),
        ctx.types().bool(),
        "field 1 is the i1 overflow bit"
    );

    let widened = fb.int_z_extend(overflowed.as_int(), i64t, "w").unwrap();
    let out = fb.int_add(value, widened, "out").unwrap();
    fb.ret(Some(out.into())).unwrap();

    let ir = module.ir_text();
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
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();

    // A second width and a second intrinsic family: the pair must not be
    // pinned to i64 or to `sadd` anywhere along the path.
    let intrinsic = module.declare_function(
        "llvm.umul.with.overflow.i32",
        fb.overflow_intrinsic_type(i32t),
        None,
    );
    let p = f.param(0).and_then(Value::as_int).unwrap();
    let narrow = fb.int_truncate(p, i32t, "n").unwrap();
    let (value, overflowed) = fb
        .call_overflow_intrinsic(
            intrinsic,
            narrow,
            i32t.const_bits(4, SignFill::Zeroed),
            "c",
            "v",
            "o",
        )
        .unwrap();

    assert_eq!(value.repr(), i32t);
    assert_eq!(overflowed.as_int().repr(), ctx.types().bool());

    let picked = fb
        .select(overflowed, i32t.const_zero(), value, "sel")
        .unwrap();
    let out = fb.int_z_extend(picked, i64t, "w").unwrap();
    fb.ret(Some(out.into())).unwrap();
    assert_valid!(module);
}

#[test]
fn test_call_overflow_intrinsic_void_callee_is_a_shape_error() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    // A void callee yields no SSA value. The "returned no value" guard is what
    // stands between a mis-declared intrinsic and a downcast on nothing.
    // A void call takes no SSA name, hence the empty call name.
    let void_fn = module.declare_function(
        "not.an.overflow.intrinsic",
        FnParams::new()
            .and(i64t)
            .and(i64t)
            .fn_type_void(ctx.types()),
        None,
    );
    let p = f.param(0).and_then(Value::as_int).unwrap();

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
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    // A callee returning a bare iN — the shape of an intrinsic declared with a
    // plain signature instead of `overflow_intrinsic_type`. The struct guard
    // must catch it here, where the message names the expectation, rather than
    // at a panicking `into_struct_value()` with no diagnostic at all.
    let scalar_fn = module.declare_function(
        "returns.a.bare.i64",
        FnParams::new().and(i64t).and(i64t).fn_type(i64t),
        None,
    );
    let p = f.param(0).and_then(Value::as_int).unwrap();

    let r = fb.call_overflow_intrinsic(scalar_fn, p, p, "c", "v", "o");
    assert!(matches!(
        r,
        Err(IrError::Shape {
            invariant: "an overflow intrinsic returns a { iN, i1 } struct",
            ..
        })
    ));
}
