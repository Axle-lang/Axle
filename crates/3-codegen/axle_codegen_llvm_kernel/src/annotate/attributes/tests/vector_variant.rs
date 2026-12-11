//! The vector routines a call names: declared with the widened signature and
//! listed on the call, or refused with the module untouched.

use crate::annotate::attributes::tests::*;
use crate::annotate::{name_vector_variants, VectorVariant};
use crate::builder::CallSite;
use crate::types::FloatBits;

/// Lanes of the fixture routine.
const LANES: u32 = 4;

/// The fixture routine's link symbol.
const ROUTINE: &str = "sine_x4";

/// `float @caller(float %x) { ret (call float @sinf(float %x)) }`, answering
/// the call.
fn sine_call<'ctx>(context: &'ctx Context, module: &Module<'ctx>) -> CallSite<'ctx> {
    let f32t = context.types().float(FloatBits::B32);
    let unary = FnParams::new().and(f32t).fn_type(f32t);
    let sinf = module.declare_function("sinf", unary, None);
    let caller = module.declare_function("caller", unary, None);
    let builder = context.open_builder();
    let ir = builder.ir();
    ir.position(ir.append_in(caller, "entry"));
    let x = caller.param(0).expect("caller has one parameter");
    let site = ir
        .call(sinf, &CallArgs::new().and(x), "y")
        .expect("a direct call");
    let y = call_site_basic(site).expect("the call yields a value");
    ir.ret(Some(y)).expect("a return");
    site
}

#[test]
fn test_name_vector_variants_declares_the_routine_and_lists_it_on_the_call() {
    let context = Context::new();
    let module = context.open_module("t");
    let site = sine_call(&context, &module);

    let variant = VectorVariant {
        lanes: LANES,
        routine: ROUTINE,
    };
    name_vector_variants(&module, site, &[variant]).expect("a float routine takes a variant");

    assert!(module.verify().is_ok(), "{}", module.ir_text());
    let ir = module.ir_text();
    assert!(
        ir.contains("declare <4 x float> @sine_x4(<4 x float>)"),
        "the routine is declared over the widened type:\n{ir}"
    );
    assert!(
        ir.contains(r#""vector-function-abi-variant"="_ZGV_LLVM_N4v_sinf(sine_x4)""#),
        "the call lists the routine under the scalar's name:\n{ir}"
    );
}

/// One lane is the scalar call: naming it would tell the vectoriser nothing,
/// and the refusal must not leave the routine declared.
#[test]
fn test_name_vector_variants_refuses_a_single_lane_and_declares_nothing() {
    let context = Context::new();
    let module = context.open_module("t");
    let site = sine_call(&context, &module);

    let variant = VectorVariant {
        lanes: 1,
        routine: ROUTINE,
    };
    assert!(name_vector_variants(&module, site, &[variant]).is_err());
    assert!(module.function(ROUTINE).is_none());
    assert!(!module.ir_text().contains("vector-function-abi-variant"));
}

/// A routine already declared with another signature is the caller's drift,
/// reported instead of declared a second time under a renamed symbol.
#[test]
fn test_name_vector_variants_refuses_a_routine_declared_otherwise() {
    let context = Context::new();
    let module = context.open_module("t");
    let site = sine_call(&context, &module);
    let f32t = context.types().float(FloatBits::B32);
    module.declare_function(ROUTINE, FnParams::new().and(f32t).fn_type(f32t), None);

    let variant = VectorVariant {
        lanes: LANES,
        routine: ROUTINE,
    };
    assert!(name_vector_variants(&module, site, &[variant]).is_err());
    assert!(!module.ir_text().contains("vector-function-abi-variant"));
}
