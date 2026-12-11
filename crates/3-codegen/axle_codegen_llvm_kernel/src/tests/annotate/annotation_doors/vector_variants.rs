//! Vector variants.

use crate::tests::annotate::annotation_doors::*;

/// A direct call to `scalar`, a function of `signature`, from a caller of the
/// same signature that returns the call's value.
fn call_to<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    scalar: &str,
    signature: FnRepr<'ctx>,
) -> CallSite<'ctx> {
    let callee = module.declare_function(scalar, signature, None);
    let caller = module.declare_function(&format!("call_{scalar}"), signature, None);
    let builder = ctx.open_builder();
    let ir = builder.ir();
    ir.position(ir.append_in(caller, "entry"));
    let args = (0..caller.param_count()).fold(CallArgs::new(), |args, index| {
        args.and(caller.param(index).expect("declared by the signature"))
    });
    let site = ir.call(callee, &args, "y").expect("a direct call");
    ir.ret(call_site_basic(site)).expect("a return");
    site
}

/// A call to `scalar` over `parameters` parameters of `bits`.
fn float_call<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    scalar: &str,
    parameters: u32,
    bits: FloatBits,
) -> CallSite<'ctx> {
    let lane = ctx.types().float(bits);
    let signature = (0..parameters)
        .fold(FnParams::new(), |params, _| params.and(lane))
        .fn_type(lane);
    call_to(ctx, module, scalar, signature)
}

fn carries_no_vector_variant(module: &Module<'_>) -> bool {
    !module.ir_text().contains("vector-function-abi-variant")
}

/// The routines are listed in the order given, comma separated, each under the
/// scalar's name: the vectoriser reads the list left to right.
#[test]
fn test_name_vector_variants_lists_every_routine_in_the_order_given() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_variants_order");
    let site = float_call(&ctx, &module, "sinf", 1, FloatBits::B32);
    let variants = [
        VectorVariant {
            lanes: WIDE_LANES,
            routine: WIDE_ROUTINE,
        },
        VectorVariant {
            lanes: NARROW_LANES,
            routine: NARROW_ROUTINE,
        },
    ];

    name_vector_variants(&module, site, &variants).expect("two float routines");

    let ir = module.ir_text();
    assert!(module.verify().is_ok(), "{ir}");
    assert!(
        ir.contains("_ZGV_LLVM_N4v_sinf(sine_x4),_ZGV_LLVM_N2v_sinf(sine_x2)"),
        "{ir}"
    );
    assert!(
        ir.contains("declare <4 x float> @sine_x4(<4 x float>)"),
        "{ir}"
    );
    assert!(
        ir.contains("declare <2 x float> @sine_x2(<2 x float>)"),
        "{ir}"
    );
}

/// Every parameter of a binary callee is a vector, and the mapping says so with
/// one marker per parameter.
#[test]
fn test_name_vector_variants_widens_every_parameter_of_a_binary_callee() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_variants_binary");
    let site = float_call(&ctx, &module, "pow", 2, FloatBits::B64);
    let variant = VectorVariant {
        lanes: NARROW_LANES,
        routine: "pow_x2",
    };

    name_vector_variants(&module, site, &[variant]).expect("a binary double routine");

    let ir = module.ir_text();
    assert!(module.verify().is_ok(), "{ir}");
    assert!(
        ir.contains("declare <2 x double> @pow_x2(<2 x double>, <2 x double>)"),
        "{ir}"
    );
    assert!(ir.contains("_ZGV_LLVM_N2vv_pow(pow_x2)"), "{ir}");
}

/// Lane counts that are not powers of two, and wider ones, are the routine's own.
#[test]
fn test_name_vector_variants_takes_any_lane_count_of_two_or_more() {
    for lanes in [3u32, 16] {
        let ctx = Context::new();
        let module = ctx.open_module("annotation_variants_lanes");
        let site = float_call(&ctx, &module, "sinf", 1, FloatBits::B32);
        let routine = format!("sine_x{lanes}");
        let variant = VectorVariant {
            lanes,
            routine: &routine,
        };

        name_vector_variants(&module, site, &[variant]).expect("a wide enough variant");

        let ir = module.ir_text();
        assert!(
            ir.contains(&format!(
                "declare <{lanes} x float> @{routine}(<{lanes} x float>)"
            )),
            "{ir}"
        );
        assert!(
            ir.contains(&format!("_ZGV_LLVM_N{lanes}v_sinf({routine})")),
            "{ir}"
        );
    }
}

/// Nothing to name is not an error and not an empty attribute.
#[test]
fn test_name_vector_variants_with_no_variant_attaches_nothing() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_variants_empty");
    let site = float_call(&ctx, &module, "sinf", 1, FloatBits::B32);

    name_vector_variants(&module, site, &[]).expect("an empty list is not a refusal");

    assert!(carries_no_vector_variant(&module));
}

/// A call through a pointer has no scalar name to map from.
#[test]
fn test_name_vector_variants_refuses_an_indirect_call() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_variants_indirect");
    let f32_ty = ctx.types().float(FloatBits::B32);
    let ptr = ctx.types().pointer();
    let unary = FnParams::new().and(f32_ty).fn_type(f32_ty);
    let caller_signature = FnParams::new().and(f32_ty).and(ptr).fn_type(f32_ty);
    let caller = module.declare_function("caller", caller_signature, None);
    let builder = ctx.open_builder();
    let ir = builder.ir();
    ir.position(ir.append_in(caller, "entry"));
    let x = caller.param(0).expect("the value");
    let target = caller
        .param(1)
        .and_then(Value::as_pointer)
        .expect("the function pointer");
    let site = ir
        .call_indirect(unary, target, &CallArgs::new().and(x), "y")
        .expect("an indirect call");
    ir.ret(call_site_basic(site)).expect("a return");
    let variant = VectorVariant {
        lanes: WIDE_LANES,
        routine: WIDE_ROUTINE,
    };

    let refused = refusal(name_vector_variants(&module, site, &[variant]));

    assert!(shape_names(&refused, "indirect"), "{refused:?}");
    assert!(module.function(WIDE_ROUTINE).is_none());
    assert!(carries_no_vector_variant(&module));
}

/// A callee that is not a function over one floating-point type is refused
/// whatever way it departs: integer, void, no parameter, or mixed widths.
#[test]
fn test_name_vector_variants_refuses_a_callee_that_is_not_uniformly_float() {
    let ctx = Context::new();
    let i32_ty = ctx.types().int(IntBits::B32);
    let f32_ty = ctx.types().float(FloatBits::B32);
    let f64_ty = ctx.types().float(FloatBits::B64);
    let shapes = [
        ("integer", FnParams::new().and(i32_ty).fn_type(i32_ty)),
        (
            "void",
            FnParams::new().and(f32_ty).fn_type_void(ctx.types()),
        ),
        ("nullary", FnParams::new().fn_type(f32_ty)),
        (
            "mixed",
            FnParams::new().and(f32_ty).and(f64_ty).fn_type(f32_ty),
        ),
    ];
    for (label, signature) in shapes {
        let module = ctx.open_module("annotation_variants_refused");
        let site = call_to(&ctx, &module, "scalar", signature);
        let variant = VectorVariant {
            lanes: WIDE_LANES,
            routine: WIDE_ROUTINE,
        };

        let refused = refusal(name_vector_variants(&module, site, &[variant]));

        assert!(
            shape_names(&refused, "floating-point"),
            "{label}: {refused:?}"
        );
        assert!(module.function(WIDE_ROUTINE).is_none(), "{label}");
        assert!(carries_no_vector_variant(&module), "{label}");
    }
}

/// Zero lanes is below the floor, and the refusal names the routine it is about.
#[test]
fn test_name_vector_variants_refuses_zero_lanes_naming_the_routine() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_variants_zero");
    let site = float_call(&ctx, &module, "sinf", 1, FloatBits::B32);
    let variant = VectorVariant {
        lanes: 0,
        routine: WIDE_ROUTINE,
    };

    let refused = refusal(name_vector_variants(&module, site, &[variant]));

    assert!(shape_names(&refused, "two lanes"), "{refused:?}");
    assert!(
        matches!(&refused, IrError::Shape { detail: Some(d), .. } if d == WIDE_ROUTINE),
        "{refused:?}"
    );
}

/// The lane floor is inclusive: two lanes is the smallest routine there is.
#[test]
fn test_name_vector_variants_admits_the_two_lane_floor() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_variants_floor");
    let site = float_call(&ctx, &module, "sinf", 1, FloatBits::B32);
    let variant = VectorVariant {
        lanes: NARROW_LANES,
        routine: NARROW_ROUTINE,
    };

    name_vector_variants(&module, site, &[variant]).expect("two lanes is a vector");

    assert!(module.ir_text().contains("_ZGV_LLVM_N2v_sinf(sine_x2)"));
}

/// A refusal anywhere in the list declares nothing, including for the variants
/// before it: a half-declared set is a module the caller cannot retry.
#[test]
fn test_name_vector_variants_declares_nothing_when_a_later_variant_is_refused() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_variants_late_refusal");
    let site = float_call(&ctx, &module, "sinf", 1, FloatBits::B32);
    let variants = [
        VectorVariant {
            lanes: WIDE_LANES,
            routine: WIDE_ROUTINE,
        },
        VectorVariant {
            lanes: 1,
            routine: NARROW_ROUTINE,
        },
    ];

    refusal(name_vector_variants(&module, site, &variants));

    assert!(module.function(WIDE_ROUTINE).is_none());
    assert!(module.function(NARROW_ROUTINE).is_none());
    assert!(carries_no_vector_variant(&module));
}

/// The same holds for a later routine already declared with another signature.
#[test]
fn test_name_vector_variants_declares_nothing_when_a_later_routine_has_drifted() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_variants_late_drift");
    let site = float_call(&ctx, &module, "sinf", 1, FloatBits::B32);
    let f32_ty = ctx.types().float(FloatBits::B32);
    module.declare_function(
        NARROW_ROUTINE,
        FnParams::new().and(f32_ty).fn_type(f32_ty),
        None,
    );
    let variants = [
        VectorVariant {
            lanes: WIDE_LANES,
            routine: WIDE_ROUTINE,
        },
        VectorVariant {
            lanes: NARROW_LANES,
            routine: NARROW_ROUTINE,
        },
    ];

    let refused = refusal(name_vector_variants(&module, site, &variants));

    assert!(shape_names(&refused, "another signature"), "{refused:?}");
    assert!(module.function(WIDE_ROUTINE).is_none());
    assert!(carries_no_vector_variant(&module));
}

/// Naming the same routine twice finds the first declaration where it should, and
/// the call still carries one list.
#[test]
fn test_name_vector_variants_twice_declares_the_routine_once() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_variants_twice");
    let site = float_call(&ctx, &module, "sinf", 1, FloatBits::B32);
    let variant = VectorVariant {
        lanes: WIDE_LANES,
        routine: WIDE_ROUTINE,
    };

    name_vector_variants(&module, site, &[variant]).expect("first naming");
    name_vector_variants(&module, site, &[variant]).expect("a matching redeclaration");

    let ir = module.ir_text();
    assert!(module.verify().is_ok(), "{ir}");
    assert_eq!(
        ir.matches("declare <4 x float> @sine_x4").count(),
        1,
        "{ir}"
    );
    assert_eq!(ir.matches("vector-function-abi-variant").count(), 1, "{ir}");
}
