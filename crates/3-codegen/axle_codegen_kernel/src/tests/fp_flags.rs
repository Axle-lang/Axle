//! Tests for [`crate::builder::fp_flags`] — the fast-math bundle and its
//! stamping.
//!
//! The two questions worth asking are the ones a wrong answer makes silent: a
//! bundle stamped on an opcode that does not accept flags, and a bundle
//! stamped on a constant. Both must be no-ops rather than refusals or panics,
//! because the direction that matters is *fewer* flags — an unstamped bundle
//! costs an optimisation, and a flag the program has not earned lets LLVM fold
//! on an assumption it does not hold.

use axle_common::IntBits;

use crate::calls::FnParams;
use crate::fp::{stamp_fast_math, stamp_fast_math_on_value, FastMath};
use crate::ir::Context;
use crate::types::FloatBits;

#[test]
fn test_the_bundle_composes_from_its_named_flags() {
    let pair = FastMath::NO_NANS | FastMath::NO_INFS;
    assert_ne!(pair, FastMath::NO_NANS);
    assert!(!pair.is_empty());
    assert!(FastMath::NONE.is_empty());
    assert_eq!(FastMath::ALL | FastMath::NO_NANS, FastMath::ALL);
}

/// An integer `add` accepts no fast-math flags. Stamping one leaves it alone
/// and leaves the module valid — the shape the vector-builtin sites rely on,
/// where the result type is not known to be floating-point at the call.
///
/// This pins the *behaviour*, not the local guard: inkwell refuses the same
/// opcode on its own, so the test stays green with the guard removed. That is
/// stated rather than hidden — the guard's value is that it makes discarding
/// inkwell's refusal provably uninteresting, and no assertion can see it.
#[test]
fn test_stamping_an_opcode_that_refuses_flags_changes_nothing() {
    let ctx = Context::new();
    let module = ctx.open_module("fmf_guard");
    let builder = ctx.open_builder();
    let i64t = ctx.types().int(IntBits::B64);
    let f = module.declare_function("f", FnParams::new().and(i64t).fn_type(i64t), None);
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    let x = f.param(0).expect("one param").as_int().unwrap();
    let sum = ir.int_add(x, x, "sum").expect("an add");
    let inst = sum.instruction().expect("the add is an instruction");
    ir.ret(Some(sum.into())).expect("a return");

    stamp_fast_math(inst, FastMath::ALL);

    assert!(module.verify().is_ok(), "the module survives the no-op");
    let ir = module.ir_text();
    assert!(
        !ir.contains("add fast") && !ir.contains("add nnan"),
        "an integer add carries no fast-math flag:\n{ir}"
    );
}

/// A constant has no backing instruction, so there is nothing to stamp. The
/// value-taking entry point answers that with silence rather than a downcast
/// that would panic on it.
#[test]
fn test_stamping_a_constant_is_silent() {
    let ctx = Context::new();
    let konst = ctx.types().float(FloatBits::B64).const_value(1.5);
    stamp_fast_math_on_value(konst.into(), FastMath::ALL);
}

/// And the flags do reach an opcode that accepts them, so the two no-ops above
/// are the guard working rather than the stamp never firing.
#[test]
fn test_the_bundle_reaches_a_float_operation() {
    let ctx = Context::new();
    let module = ctx.open_module("fmf_reach");
    let builder = ctx.open_builder();
    let f64t = ctx.types().float(FloatBits::B64);
    let f = module.declare_function("f", FnParams::new().and(f64t).fn_type(f64t), None);
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    let x = f.param(0).expect("one param").as_float().unwrap();
    let sum = ir.float_add(x, x, "sum").expect("an fadd");
    ir.ret(Some(sum.into())).expect("a return");

    stamp_fast_math_on_value(sum.into(), FastMath::ALL);

    let ir = module.ir_text();
    assert!(
        ir.contains("fadd fast"),
        "the bundle reached the fadd:\n{ir}"
    );
}
