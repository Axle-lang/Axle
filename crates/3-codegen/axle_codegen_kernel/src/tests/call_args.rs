//! [`CallArgs`] — the parameter types a call implies, and the mismatch it can
//! then be caught in.
//!
//! The property under test is that the signature is *derived*: a builder that
//! stored the types beside the values could hand a declaration one width and a
//! call another, and the two would agree with each other while disagreeing with
//! the callee. So the assertions read the derived list back and compare it
//! against what LLVM says the arguments are.

use inkwell::context::Context;

use crate::calls::{ArgMismatch, CallArgs, FnParams};

/// The declared parameters are the arguments' own types, in order — not a
/// second list a caller could get wrong. Read back off the signature, which is
/// where the derivation becomes observable.
#[test]
fn test_the_signature_declares_the_arguments_own_types_in_order() {
    let ctx = Context::create();
    let args = CallArgs::new()
        .and(ctx.i32_type().const_int(1, false))
        .and(ctx.ptr_type(inkwell::AddressSpace::default()).const_null())
        .and(ctx.f64_type().const_float(2.0));

    let declared = args
        .fn_type_void(&ctx)
        .expect("value operands have types")
        .get_param_types();
    assert_eq!(declared.len(), 3, "one parameter per argument");
    assert!(declared[0].is_int_type(), "an i32 argument declares an int");
    assert!(
        declared[1].is_pointer_type(),
        "a pointer argument declares a pointer"
    );
    assert!(
        declared[2].is_float_type(),
        "an f64 argument declares a float"
    );
}

/// The signature answers what the caller names, over the parameters it did not
/// have to name.
#[test]
fn test_fn_type_takes_the_arguments_and_the_stated_return() {
    let ctx = Context::create();
    let i64t = ctx.i64_type();
    let args = CallArgs::new().and(i64t.const_int(7, false));

    let ty = args.fn_type(i64t.into()).expect("a signature");
    assert_eq!(ty.count_param_types(), 1);
    assert_eq!(ty.get_return_type(), Some(i64t.into()));

    let void_ty = args.fn_type_void(&ctx).expect("a void signature");
    assert_eq!(void_ty.get_return_type(), None);
    assert_eq!(
        void_ty.count_param_types(),
        1,
        "the parameters are the same"
    );
}

/// A call whose arguments the callee does not take is caught, and the report
/// says which argument and what the two sides declare.
#[test]
fn test_mismatch_against_names_the_argument_and_both_widths() {
    let ctx = Context::create();
    let module = ctx.create_module("args");
    let i64t = ctx.i64_type();
    let i32t = ctx.i32_type();
    let callee = module.add_function("takes_i64", i64t.fn_type(&[i64t.into()], false), None);

    let right = CallArgs::new().and(i64t.const_int(1, false));
    assert_eq!(
        right.mismatch_against(callee).expect("a verdict"),
        None,
        "an argument of the declared width fits"
    );

    let narrow = CallArgs::new().and(i32t.const_int(1, false));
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
    let ctx = Context::create();
    let module = ctx.create_module("args_count");
    let i64t = ctx.i64_type();
    let callee = module.add_function("takes_one", i64t.fn_type(&[i64t.into()], false), None);

    let two = CallArgs::new()
        .and(i64t.const_int(1, false))
        .and(i64t.const_int(2, false));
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
    let ctx = Context::create();
    let params = FnParams::new()
        .and(ctx.ptr_type(inkwell::AddressSpace::default()))
        .and(ctx.i64_type());

    let declared = params.fn_type_void(&ctx).get_param_types();
    assert!(
        declared[0].is_pointer_type(),
        "slot 0 is what was pushed first"
    );
    assert!(declared[1].is_int_type(), "and slot 1 what followed");
}
