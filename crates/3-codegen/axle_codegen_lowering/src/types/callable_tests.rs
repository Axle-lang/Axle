//! Unit tests of the `callable` module.

use axle_hir_core::ty::ArraySize;

use axle_codegen_llvm_kernel::ir::Context;
use axle_codegen_llvm_kernel::types::FloatBits;

use super::*;

/// The tagged shape adds the failure record and the pair, and nothing else:
/// the user parameters keep their slots, which is what every
/// param-position stamp rests on.
#[test]
fn tagged_carries_one_more_parameter_and_a_tagged_return() {
    let ctx = Context::new();
    let m = HirTypeMapper::new(ctx.types());
    let params = [
        AbiParam::of_function_value(&HirType::I32),
        AbiParam::of_function_value(&HirType::Bool),
    ];

    let plain = m
        .callable_fn_type(&HirType::Unit, &params, CallShape::Fat, FailShape::None)
        .expect("a plain shape");
    let tagged = m
        .callable_fn_type(&HirType::Unit, &params, CallShape::Fat, FailShape::Tagged)
        .expect("a tagged shape");

    assert_eq!(
        tagged.param_count(),
        plain.param_count() + 1,
        "the failure record is one parameter"
    );
    assert!(plain.returns().is_none(), "a `void` callee answers nothing");
    assert!(
        tagged.returns().is_some(),
        "and the tagged one answers with its tag"
    );
}

/// The tag leads the return, so a `void` callee's pair is the tag alone.
#[test]
fn tagged_void_returns_the_tag_alone() {
    let ctx = Context::new();
    let m = HirTypeMapper::new(ctx.types());
    let tagged = m
        .callable_fn_type(&HirType::Unit, &[], CallShape::Thin, FailShape::Tagged)
        .expect("a tagged shape");
    assert_eq!(
        tagged
            .returns()
            .expect("a tagged callee returns a value")
            .as_int()
            .expect("the tag is an integer")
            .bits(),
        64,
        "`void ! E` answers with the tag and nothing else"
    );
}

/// The LLVM spelling of each parameter slot, in order.
fn param_spellings(signature: FnRepr<'_>) -> Vec<String> {
    signature.params().iter().map(ToString::to_string).collect()
}

/// The LLVM spelling of the return, or `None` for a `void` callee.
fn return_spelling(signature: FnRepr<'_>) -> Option<String> {
    signature.returns().map(|ret| ret.to_string())
}

/// A function value's parameter carries no passing mode: a by-address
/// parameter is not a function value.
#[test]
fn test_abi_param_of_function_value_is_passed_by_value() {
    let ty = HirType::I32;

    let param = AbiParam::of_function_value(&ty);

    assert!(matches!(param.ty, HirType::I32));
    assert_eq!(param.passing, ParamPassing::ByValue);
}

/// A declared parameter keeps both halves of what sema stamped, since the
/// LLVM slot depends on the pair.
#[test]
fn test_abi_param_declared_reads_the_type_and_the_passing_mode() {
    let declared = HirParameter {
        ty: HirType::I64,
        passing: ParamPassing::ByAddress,
        ..Default::default()
    };

    let param = AbiParam::declared(&declared);

    assert!(matches!(param.ty, HirType::I64));
    assert_eq!(param.passing, ParamPassing::ByAddress);
}

/// The fat value is two pointers: the code address and the environment.
#[test]
fn test_closure_fat_type_is_a_code_and_environment_pointer_pair() {
    let ctx = Context::new();
    let m = HirTypeMapper::new(ctx.types());

    assert_eq!(Repr::from(m.closure_fat_type()).to_string(), "{ ptr, ptr }");
}

/// A thin signature takes exactly the declared parameters; the fat one adds
/// the environment last, so the user parameters keep slots `0..n`.
#[test]
fn test_callable_fn_type_fat_appends_the_environment_after_the_user_parameters() {
    let ctx = Context::new();
    let m = HirTypeMapper::new(ctx.types());
    let params = [
        AbiParam::of_function_value(&HirType::I32),
        AbiParam::of_function_value(&HirType::Bool),
    ];

    let thin = m
        .callable_fn_type(&HirType::Unit, &params, CallShape::Thin, FailShape::None)
        .expect("a thin shape");
    let fat = m
        .callable_fn_type(&HirType::Unit, &params, CallShape::Fat, FailShape::None)
        .expect("a fat shape");

    assert_eq!(param_spellings(thin), ["i32", "i1"]);
    assert_eq!(param_spellings(fat), ["i32", "i1", "ptr"]);
}

/// The failure record sits after the user parameters and before the
/// environment, which is last in every fat signature.
#[test]
fn test_callable_fn_type_tagged_fat_orders_failure_record_before_environment() {
    let ctx = Context::new();
    let m = HirTypeMapper::new(ctx.types());
    let params = [AbiParam::of_function_value(&HirType::F64)];

    let signature = m
        .callable_fn_type(&HirType::Unit, &params, CallShape::Fat, FailShape::Tagged)
        .expect("a tagged fat shape");

    assert_eq!(param_spellings(signature), ["double", "ptr", "ptr"]);
}

/// A thin tagged signature has the failure record as its last parameter and
/// no environment.
#[test]
fn test_callable_fn_type_tagged_thin_ends_with_the_failure_record() {
    let ctx = Context::new();
    let m = HirTypeMapper::new(ctx.types());
    let params = [AbiParam::of_function_value(&HirType::I8)];

    let signature = m
        .callable_fn_type(&HirType::Unit, &params, CallShape::Thin, FailShape::Tagged)
        .expect("a tagged thin shape");

    assert_eq!(param_spellings(signature), ["i8", "ptr"]);
}

/// A non-`void` tagged callee returns the pair `{ i64 tag, T }`.
#[test]
fn test_callable_fn_type_tagged_return_is_the_tag_and_value_pair() {
    let ctx = Context::new();
    let m = HirTypeMapper::new(ctx.types());

    let signature = m
        .callable_fn_type(&HirType::I32, &[], CallShape::Thin, FailShape::Tagged)
        .expect("a tagged shape");

    assert_eq!(return_spelling(signature).as_deref(), Some("{ i64, i32 }"));
}

/// An untagged callee returns what it declares, and nothing for `Unit`.
#[test]
fn test_callable_fn_type_untagged_return_is_the_declared_type() {
    let ctx = Context::new();
    let m = HirTypeMapper::new(ctx.types());

    let valued = m
        .callable_fn_type(&HirType::F32, &[], CallShape::Thin, FailShape::None)
        .expect("a valued shape");
    let unit = m
        .callable_fn_type(&HirType::Unit, &[], CallShape::Thin, FailShape::None)
        .expect("a unit shape");

    assert_eq!(return_spelling(valued).as_deref(), Some("float"));
    assert_eq!(return_spelling(unit), None);
}

/// A by-address parameter is the caller's storage, whatever its type.
#[test]
fn test_callable_fn_type_by_address_parameter_is_a_pointer_slot() {
    let ctx = Context::new();
    let m = HirTypeMapper::new(ctx.types());
    let ty = HirType::I32;
    let params = [AbiParam {
        ty: &ty,
        passing: ParamPassing::ByAddress,
    }];

    let signature = m
        .callable_fn_type(&HirType::Unit, &params, CallShape::Thin, FailShape::None)
        .expect("a by-address shape");

    assert_eq!(param_spellings(signature), ["ptr"]);
}

/// A static array parameter is passed by its address, not copied in.
#[test]
fn test_callable_fn_type_static_array_parameter_is_a_pointer_slot() {
    let ctx = Context::new();
    let m = HirTypeMapper::new(ctx.types());
    let array = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(4),
    };
    let params = [AbiParam::of_function_value(&array)];

    let signature = m
        .callable_fn_type(&HirType::Unit, &params, CallShape::Thin, FailShape::None)
        .expect("an array-parameter shape");

    assert_eq!(param_spellings(signature), ["ptr"]);
}

/// The code-pointer signature is the fat one with no failure record.
#[test]
fn test_closure_code_fn_type_is_the_untagged_fat_signature() {
    let ctx = Context::new();
    let m = HirTypeMapper::new(ctx.types());
    let params = [AbiParam::of_function_value(&HirType::I64)];

    let closure = m
        .closure_code_fn_type(&HirType::I32, &params)
        .expect("a closure code signature");
    let fat = m
        .callable_fn_type(&HirType::I32, &params, CallShape::Fat, FailShape::None)
        .expect("a fat shape");

    assert_eq!(closure, fat);
    assert_eq!(param_spellings(closure), ["i64", "ptr"]);
}

/// A parameter type the mapper refuses is the signature's refusal, not a
/// placeholder slot.
#[test]
fn test_callable_fn_type_refuses_an_unlowerable_parameter() {
    let ctx = Context::new();
    let m = HirTypeMapper::new(ctx.types());
    let params = [AbiParam::of_function_value(&HirType::Error)];

    let signature = m.callable_fn_type(&HirType::Unit, &params, CallShape::Thin, FailShape::None);

    assert!(signature.is_err());
}

/// The same refusal applies to the return type.
#[test]
fn test_callable_fn_type_refuses_an_unlowerable_return() {
    let ctx = Context::new();
    let m = HirTypeMapper::new(ctx.types());

    let signature = m.callable_fn_type(&HirType::Error, &[], CallShape::Thin, FailShape::None);

    assert!(signature.is_err());
}

/// An untagged callee's return passes through unchanged, `void` included.
#[test]
fn test_carry_failure_none_shape_leaves_the_return_alone() {
    let ctx = Context::new();
    let m = HirTypeMapper::new(ctx.types());
    let value = Repr::from(ctx.types().int(IntBits::B16));

    assert_eq!(m.carry_failure(Some(value), FailShape::None), Some(value));
    assert_eq!(m.carry_failure(None, FailShape::None), None);
}

/// The tag leads the pair whatever the value is.
#[test]
fn test_carry_failure_tagged_pairs_the_tag_before_the_value() {
    let ctx = Context::new();
    let m = HirTypeMapper::new(ctx.types());
    let value = Repr::from(ctx.types().float(FloatBits::B64));

    let carried = m
        .carry_failure(Some(value), FailShape::Tagged)
        .expect("a tagged callee returns a pair");

    assert_eq!(carried.to_string(), "{ i64, double }");
}
