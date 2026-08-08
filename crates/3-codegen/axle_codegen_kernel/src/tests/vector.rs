//! The SIMD surface of [`FnBuilder`](crate::FnBuilder): lane-wise compares,
//! element access, and `shufflevector`.
//!
//! These five wrappers pin inkwell's math-value generics to `VectorValue`,
//! which is what makes a *scalar* operand a compile error instead of a
//! silently scalar instruction on a vector path. What they cannot pin is the
//! result shape, so the tests read it back: a lane-wise compare must yield
//! one `i1` per lane (a `<4 x i32>` compare producing a scalar `i1` would be
//! a wrongly narrowed mask feeding every masked store downstream).
//!
//! Operands are function parameters, never constants: LLVM folds a compare
//! of two constant vectors, and a folded test proves nothing about the
//! instruction the wrapper emits.

use crate::builder::IrError;
use crate::FnBuilder;
use inkwell::builder::{Builder, BuilderError};
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::types::VectorType;
use inkwell::values::{FunctionValue, VectorValue};
use inkwell::{FloatPredicate, IntPredicate};

/// `fn f(<4 x i32>, <4 x i32>, <4 x float>, <4 x float>)`, positioned at its
/// entry block — non-constant operands of both element kinds.
fn vec_fn_fixture(ctx: &Context) -> (Module<'_>, Builder<'_>, FunctionValue<'_>) {
    let module = ctx.create_module("t");
    let builder = ctx.create_builder();
    let i32x4 = ctx.i32_type().vec_type(4);
    let f32x4 = ctx.f32_type().vec_type(4);
    let f = module.add_function(
        "f",
        ctx.void_type().fn_type(
            &[i32x4.into(), i32x4.into(), f32x4.into(), f32x4.into()],
            false,
        ),
        None,
    );
    builder.position_at_end(ctx.append_basic_block(f, "entry"));
    (module, builder, f)
}

/// The two `<4 x i32>` parameters.
fn int_params(f: FunctionValue<'_>) -> (VectorValue<'_>, VectorValue<'_>) {
    (
        f.get_nth_param(0).expect("param 0").into_vector_value(),
        f.get_nth_param(1).expect("param 1").into_vector_value(),
    )
}

/// The two `<4 x float>` parameters.
fn float_params(f: FunctionValue<'_>) -> (VectorValue<'_>, VectorValue<'_>) {
    (
        f.get_nth_param(2).expect("param 2").into_vector_value(),
        f.get_nth_param(3).expect("param 3").into_vector_value(),
    )
}

#[test]
fn test_vector_int_compare_yields_one_i1_per_lane() {
    let ctx = Context::create();
    let (module, builder, f) = vec_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let (a, b) = int_params(f);

    let mask = fb
        .vector_int_compare(IntPredicate::SGT, a, b, "m")
        .expect("both operands are <4 x i32>");
    fb.ret(None).expect("terminate");

    assert_eq!(mask.get_type().get_size(), 4, "one lane in, one lane out");
    assert_eq!(
        mask.get_type()
            .get_element_type()
            .into_int_type()
            .get_bit_width(),
        1,
        "a lane-wise compare yields i1 lanes, not the operand width"
    );
    let ir = module.print_to_string().to_string();
    assert!(
        ir.contains("icmp sgt <4 x i32>"),
        "the predicate and operand type must reach the IR; got:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_vector_float_compare_yields_one_i1_per_lane() {
    let ctx = Context::create();
    let (module, builder, f) = vec_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let (a, b) = float_params(f);

    let mask = fb
        .vector_float_compare(FloatPredicate::OLT, a, b, "m")
        .expect("both operands are <4 x float>");
    fb.ret(None).expect("terminate");

    assert_eq!(mask.get_type().get_size(), 4);
    assert_eq!(
        mask.get_type()
            .get_element_type()
            .into_int_type()
            .get_bit_width(),
        1,
        "a float compare still yields an i1 mask"
    );
    let ir = module.print_to_string().to_string();
    assert!(
        ir.contains("fcmp olt <4 x float>"),
        "the ordered predicate must reach the IR; got:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_insert_element_then_extract_element_round_trips_the_lane() {
    let ctx = Context::create();
    let (module, builder, f) = vec_fn_fixture(&ctx);
    let i32t = ctx.i32_type();
    let fb = FnBuilder::new(&ctx, &builder);
    let (a, _) = int_params(f);
    let lane = i32t.const_int(2, false);

    let widened = fb
        .insert_element(a, i32t.const_int(42, false), lane, "ins")
        .expect("a scalar of the element type goes into a lane");
    let read_back = fb
        .extract_element(widened, lane, "ext")
        .expect("the same lane reads back");
    fb.ret(None).expect("terminate");

    assert_eq!(
        widened.get_type().get_size(),
        4,
        "insertelement preserves the vector's lane count"
    );
    assert_eq!(
        read_back.into_int_value().get_type().get_bit_width(),
        32,
        "extractelement yields the ELEMENT type, not the vector"
    );
    let ir = module.print_to_string().to_string();
    assert!(ir.contains("insertelement"), "got:\n{ir}");
    assert!(ir.contains("extractelement"), "got:\n{ir}");
    assert_valid!(module);
}

#[test]
fn test_shuffle_vector_interleaves_lanes_from_both_operands() {
    let ctx = Context::create();
    let (module, builder, f) = vec_fn_fixture(&ctx);
    let i32t = ctx.i32_type();
    let fb = FnBuilder::new(&ctx, &builder);
    let (a, b) = int_params(f);
    // The mask indexes the two operands as one 8-lane sequence: 0..3 select
    // from `a`, 4..7 from `b`. Constant i32 lanes — LLVM rejects any other
    // mask operand.
    let mask = VectorType::const_vector(&[
        i32t.const_int(0, false),
        i32t.const_int(4, false),
        i32t.const_int(1, false),
        i32t.const_int(5, false),
    ]);

    let shuffled = fb
        .shuffle_vector(a, b, mask, "sh")
        .expect("a constant i32 mask over two <4 x i32> operands");
    fb.ret(None).expect("terminate");

    assert_eq!(
        shuffled.get_type().get_size(),
        4,
        "the result's lane count is the MASK's, not the operands'"
    );
    let ir = module.print_to_string().to_string();
    assert!(ir.contains("shufflevector <4 x i32>"), "got:\n{ir}");
    assert!(
        ir.contains("i32 0, i32 4, i32 1, i32 5"),
        "the mask lanes must reach the IR verbatim; got:\n{ir}"
    );
    assert_valid!(module);
}

/// Every vector op is guarded by the same position check as the scalar
/// surface: with no block positioned they must return an error, not emit
/// into nowhere. This is the degenerate case the module had no coverage for.
#[test]
fn test_vector_ops_on_an_unpositioned_builder_are_builder_errors() {
    let ctx = Context::create();
    let module = ctx.create_module("t");
    let i32t = ctx.i32_type();
    let f32t = ctx.f32_type();
    let iv = i32t.vec_type(4).const_zero();
    let fv = f32t.vec_type(4).const_zero();
    let idx = i32t.const_zero();
    // Deliberately never positioned.
    let builder = ctx.create_builder();
    let fb = FnBuilder::new(&ctx, &builder);

    let results = [
        fb.vector_int_compare(IntPredicate::EQ, iv, iv, "a").err(),
        fb.vector_float_compare(FloatPredicate::OEQ, fv, fv, "b")
            .err(),
        fb.insert_element(iv, i32t.const_zero(), idx, "c").err(),
        fb.extract_element(iv, idx, "d").err(),
        fb.shuffle_vector(iv, iv, iv, "e").err(),
    ];

    for r in results {
        assert!(
            matches!(r, Some(IrError::Builder(BuilderError::UnsetPosition))),
            "an unpositioned builder must refuse the op, got {r:?}"
        );
    }
    let ir = module.print_to_string().to_string();
    assert!(!ir.contains("icmp"), "nothing may have been emitted:\n{ir}");
}
