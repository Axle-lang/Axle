//! [`CallArgs`] — the parameter types a call implies, and the mismatch it can
//! then be caught in.
//!
//! The property under test is that the signature is *derived*: a builder that
//! stored the types beside the values could hand a declaration one width and a
//! call another, and the two would agree with each other while disagreeing with
//! the callee. So the assertions read the derived list back and compare it
//! against what LLVM says the arguments are.

use axle_common::IntBits;

use crate::calls::{ArgMismatch, CallArgs, FnParams};
use crate::ir::Context;
use crate::types::FloatBits;
use crate::widths::SignFill;

/// The declared parameters are the arguments' own types, in order — not a
/// second list a caller could get wrong. Read back off the signature, which is
/// where the derivation becomes observable.
#[test]
fn test_the_signature_declares_the_arguments_own_types_in_order() {
    let ctx = Context::new();
    let args = CallArgs::new()
        .and(
            ctx.types()
                .int(IntBits::B32)
                .const_bits(1, SignFill::Zeroed),
        )
        .and(ctx.types().pointer().const_null())
        .and(ctx.types().float(FloatBits::B64).const_value(2.0));

    let declared = args
        .fn_type_void(ctx.types())
        .expect("value operands have types")
        .params();
    assert_eq!(declared.len(), 3, "one parameter per argument");
    assert!(
        declared[0].as_int().is_some(),
        "an i32 argument declares an int"
    );
    assert!(
        declared[1].as_pointer().is_some(),
        "a pointer argument declares a pointer"
    );
    assert!(
        declared[2].as_float().is_some(),
        "an f64 argument declares a float"
    );
}

/// The signature answers what the caller names, over the parameters it did not
/// have to name.
#[test]
fn test_fn_type_takes_the_arguments_and_the_stated_return() {
    let ctx = Context::new();
    let i64t = ctx.types().int(IntBits::B64);
    let args = CallArgs::new().and(i64t.const_bits(7, SignFill::Zeroed));

    let ty = args.fn_type(i64t).expect("a signature");
    assert_eq!(ty.param_count(), 1);
    assert_eq!(ty.returns(), Some(i64t.into()));

    let void_ty = args.fn_type_void(ctx.types()).expect("a void signature");
    assert_eq!(void_ty.returns(), None);
    assert_eq!(void_ty.param_count(), 1, "the parameters are the same");
}

/// A call whose arguments the callee does not take is caught, and the report
/// says which argument and what the two sides declare.
#[test]
fn test_mismatch_against_names_the_argument_and_both_widths() {
    let ctx = Context::new();
    let module = ctx.open_module("args");
    let i64t = ctx.types().int(IntBits::B64);
    let i32t = ctx.types().int(IntBits::B32);
    let callee =
        module.declare_function("takes_i64", FnParams::new().and(i64t).fn_type(i64t), None);

    let right = CallArgs::new().and(i64t.const_bits(1, SignFill::Zeroed));
    assert_eq!(
        right.mismatch_against(callee).expect("a verdict"),
        None,
        "an argument of the declared width fits"
    );

    let narrow = CallArgs::new().and(i32t.const_bits(1, SignFill::Zeroed));
    match narrow.mismatch_against(callee).expect("a verdict") {
        Some(ArgMismatch::Type {
            index,
            declared,
            given,
        }) => {
            assert_eq!(index, 0, "the report names the argument");
            assert_eq!(declared, "i64", "and what the callee takes");
            assert_eq!(given, "i32", "and what was passed");
        }
        other => panic!("a narrow argument must be refused by type, got {other:?}"),
    }
}

/// A wrong *count* is a different answer from a wrong type, because it points
/// at a different mistake: the call was written against another signature.
#[test]
fn test_mismatch_against_reports_a_wrong_argument_count() {
    let ctx = Context::new();
    let module = ctx.open_module("args_count");
    let i64t = ctx.types().int(IntBits::B64);
    let callee =
        module.declare_function("takes_one", FnParams::new().and(i64t).fn_type(i64t), None);

    let two = CallArgs::new()
        .and(i64t.const_bits(1, SignFill::Zeroed))
        .and(i64t.const_bits(2, SignFill::Zeroed));
    assert_eq!(
        two.mismatch_against(callee).expect("a verdict"),
        Some(ArgMismatch::Count {
            declared: 1,
            given: 2
        }),
    );
}

/// [`FnParams`] is the same signature builder where there are no values yet —
/// a function about to be defined, whose parameter types come from the front
/// end rather than from anything already lowered.
#[test]
fn test_fn_params_declares_what_it_was_pushed_in_order() {
    let ctx = Context::new();
    let params = FnParams::new()
        .and(ctx.types().pointer())
        .and(ctx.types().int(IntBits::B64));

    let declared = params.fn_type_void(ctx.types()).params();
    assert!(
        declared[0].as_pointer().is_some(),
        "slot 0 is what was pushed first"
    );
    assert!(declared[1].as_int().is_some(), "and slot 1 what followed");
}
