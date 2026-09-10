//! The `expect_*` downcast matrix and [`call_site_basic`].
//!
//! These are the crate's answer to inkwell's `into_*_value()`, which
//! aborts the process on a kind mismatch with no diagnostic. The claim
//! "they never panic" is only worth what its refusal tests prove, so each
//! `expect_*` is fed **every** `BasicValueEnum` kind: the one it names
//! must pass, and all six others must come back as `IrError::Shape`
//! carrying the caller's invariant verbatim.
//!
//! Feeding the whole matrix (rather than one wrong kind) is what catches
//! an arm quietly dropped from an exhaustive `match` — a scalable vector
//! folded in with fixed-width vectors, say, would only show up here.

use inkwell::context::Context;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{AggregateValueEnum, BasicValueEnum};
use inkwell::AddressSpace;

use super::i64_fn_fixture;
use crate::builder::call_site_basic;
use crate::calls::CallArgs;
use crate::downcast::{
    expect_aggregate_struct, expect_float, expect_int, expect_ptr, expect_struct, expect_vector,
};
use crate::ir::{FnBuilder, IrError};

/// One value of every [`BasicValueEnum`] kind, tagged with its kind name so
/// a failure says which arm regressed.
fn every_basic_value_kind(ctx: &Context) -> Vec<(&'static str, BasicValueEnum<'_>)> {
    let i64t = ctx.i64_type();
    vec![
        ("int", i64t.const_zero().into()),
        ("float", ctx.f64_type().const_zero().into()),
        (
            "ptr",
            ctx.ptr_type(AddressSpace::default()).const_null().into(),
        ),
        (
            "struct",
            ctx.struct_type(&[i64t.into()], false).const_zero().into(),
        ),
        ("array", i64t.array_type(2).const_zero().into()),
        ("vector", i64t.vec_type(4).const_zero().into()),
        (
            "scalable_vector",
            i64t.scalable_vec_type(4).const_zero().into(),
        ),
    ]
}

/// Drive one `expect_*` over the whole kind matrix: `$accepted` must be the
/// only kind that succeeds, every other must surface `$invariant` as a
/// `Shape` error. A macro rather than a fn: each `expect_*` returns a
/// different inkwell value type whose lifetime is tied to the input's.
macro_rules! assert_only_kind_accepted {
    ($expect:path, $accepted:literal, $invariant:literal) => {{
        let ctx = Context::create();
        for (kind, value) in every_basic_value_kind(&ctx) {
            let got = $expect(value, $invariant);
            if kind == $accepted {
                assert!(
                    got.is_ok(),
                    "the {kind} kind is what `{}` names: it must be accepted",
                    $invariant
                );
                continue;
            }
            match got {
                Err(IrError::Shape { invariant: msg, .. }) => assert_eq!(
                    msg, $invariant,
                    "the {kind} kind must surface the caller's own invariant"
                ),
                Err(other) => panic!("the {kind} kind must be a Shape error, got {other:?}"),
                Ok(_) => panic!("the {kind} kind must not be accepted as {}", $accepted),
            }
        }
    }};
}

#[test]
fn test_expect_int_accepts_only_the_int_kind() {
    assert_only_kind_accepted!(expect_int, "int", "arith operand must be an int");
}

#[test]
fn test_expect_float_accepts_only_the_float_kind() {
    assert_only_kind_accepted!(expect_float, "float", "fp operand must be a float");
}

#[test]
fn test_expect_ptr_accepts_only_the_pointer_kind() {
    assert_only_kind_accepted!(expect_ptr, "ptr", "receiver must be a pointer");
}

#[test]
fn test_expect_struct_accepts_only_the_struct_kind() {
    assert_only_kind_accepted!(expect_struct, "struct", "aggregate must be a struct");
}

#[test]
fn test_expect_vector_accepts_only_the_fixed_width_vector_kind() {
    // A scalable vector is a distinct LLVM kind and must be refused: folding
    // it in with fixed-width vectors would hand a lowerer a lane count it
    // cannot know at build time.
    assert_only_kind_accepted!(expect_vector, "vector", "simd operand must be a vector");
}

#[test]
fn test_expect_aggregate_struct_accepts_the_struct_arm() {
    let ctx = Context::create();
    let st = ctx.struct_type(&[ctx.i64_type().into()], false);
    let agg: AggregateValueEnum = st.const_zero().into();

    assert!(expect_aggregate_struct(agg, "must be a struct").is_ok());
}

#[test]
fn test_expect_aggregate_struct_refuses_the_array_arm() {
    let ctx = Context::create();
    let agg: AggregateValueEnum = ctx.i64_type().array_type(2).const_zero().into();

    // The insert/extract-value surface hands back an AggregateValueEnum, whose
    // other arm is an array — the one mismatch this downcast can meet.
    assert!(matches!(
        expect_aggregate_struct(agg, "fat pointer is a struct"),
        Err(IrError::Shape {
            invariant: "fat pointer is a struct",
            ..
        })
    ));
}

#[test]
fn test_call_site_basic_on_a_value_returning_call_is_some() {
    let ctx = Context::create();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let callee = module.add_function("g", i64t.fn_type(&[], false), None);
    let fb = FnBuilder::new(&ctx, &builder);

    let site = fb.call(callee, &CallArgs::new(), "c").unwrap();
    let returned = call_site_basic(site).expect("an i64-returning call yields a basic value");

    let want: BasicTypeEnum = i64t.into();
    assert_eq!(
        returned.get_type(),
        want,
        "the callee's return type must survive the reduction"
    );
}

#[test]
fn test_call_site_basic_on_a_void_call_is_none() {
    let ctx = Context::create();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let callee = module.add_function("g", ctx.void_type().fn_type(&[], false), None);
    let fb = FnBuilder::new(&ctx, &builder);

    // A void call names no SSA value, so the call site must reduce to `None`
    // rather than to a placeholder a downcast would then mis-read.
    let site = fb.call(callee, &CallArgs::new(), "").unwrap();
    assert!(call_site_basic(site).is_none());
}

#[test]
fn test_call_site_basic_on_a_struct_returning_call_is_some() {
    let ctx = Context::create();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let st = ctx.struct_type(&[i64t.into(), ctx.bool_type().into()], false);
    let callee = module.add_function("g", st.fn_type(&[], false), None);
    let fb = FnBuilder::new(&ctx, &builder);

    // The `{ iN, i1 }` shape the overflow intrinsics ride: an aggregate return
    // is still a basic value, so the reduction must not treat it as void.
    let site = fb.call(callee, &CallArgs::new(), "c").unwrap();
    let returned = call_site_basic(site).expect("a struct-returning call yields a basic value");

    assert!(expect_struct(returned, "aggregate return is a struct").is_ok());
}
