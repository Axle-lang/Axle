//! The SIMD surface of [`FnBuilder`](crate::ir::FnBuilder): lane-wise compares,
//! element access, and `shufflevector`.
//!
//! These five doors take [`Vector`](crate::ir::Vector) operands, which is what
//! makes a *scalar* operand a compile error instead of a silently scalar
//! instruction on a vector path. What the types cannot pin is the result
//! shape, so the tests read it back: a lane-wise compare must yield one `i1`
//! per lane (a `<4 x i32>` compare producing a scalar `i1` would be a wrongly
//! narrowed mask feeding every masked store downstream).
//!
//! Operands are function parameters, never constants: LLVM folds a compare
//! of two constant vectors, and a folded test proves nothing about the
//! instruction the door emits.

use axle_common::IntBits;

use crate::builder::{FloatCmp, IntCmp, IrError, OrderRel};
use crate::calls::FnParams;
use crate::ir::{Builder, Context, Function, Value, Vector};
use crate::module::Module;
use crate::types::FloatBits;
use crate::widths::SignFill;

/// `fn f(<4 x i32>, <4 x i32>, <4 x float>, <4 x float>)`, positioned at its
/// entry block — non-constant operands of both element kinds.
fn vec_fn_fixture(ctx: &Context) -> (Module<'_>, Builder<'_>, Function<'_>) {
    let module = ctx.open_module("t");
    let builder = ctx.open_builder();
    let types = ctx.types();
    let i32x4 = types
        .vector(types.int(IntBits::B32), 4)
        .expect("i32 is a lane type");
    let f32x4 = types
        .vector(types.float(FloatBits::B32), 4)
        .expect("float is a lane type");
    let signature = FnParams::new()
        .and(i32x4)
        .and(i32x4)
        .and(f32x4)
        .and(f32x4)
        .fn_type_void(types);
    let f = module.declare_function("f", signature, None);
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    (module, builder, f)
}

/// The two `<4 x i32>` parameters.
fn int_params(f: Function<'_>) -> (Vector<'_>, Vector<'_>) {
    (
        f.param(0).and_then(Value::as_vector).expect("param 0"),
        f.param(1).and_then(Value::as_vector).expect("param 1"),
    )
}

/// The two `<4 x float>` parameters.
fn float_params(f: Function<'_>) -> (Vector<'_>, Vector<'_>) {
    (
        f.param(2).and_then(Value::as_vector).expect("param 2"),
        f.param(3).and_then(Value::as_vector).expect("param 3"),
    )
}

#[test]
fn test_vector_int_compare_yields_one_i1_per_lane() {
    let ctx = Context::new();
    let (module, builder, f) = vec_fn_fixture(&ctx);
    let fb = builder.ir();
    let (a, b) = int_params(f);

    let mask = fb
        .vector_int_compare(IntCmp::signed(OrderRel::Gt), a, b, "m")
        .expect("both operands are <4 x i32>");
    fb.ret(None).expect("terminate");

    assert_eq!(mask.repr().lanes(), 4, "one lane in, one lane out");
    assert_eq!(
        mask.repr().element().as_int().expect("an i1 lane").bits(),
        1,
        "a lane-wise compare yields i1 lanes, not the operand width"
    );
    let ir = module.ir_text();
    assert!(
        ir.contains("icmp sgt <4 x i32>"),
        "the predicate and operand type must reach the IR; got:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_vector_float_compare_yields_one_i1_per_lane() {
    let ctx = Context::new();
    let (module, builder, f) = vec_fn_fixture(&ctx);
    let fb = builder.ir();
    let (a, b) = float_params(f);

    let mask = fb
        .vector_float_compare(FloatCmp::Lt, a, b, "m")
        .expect("both operands are <4 x float>");
    fb.ret(None).expect("terminate");

    assert_eq!(mask.repr().lanes(), 4);
    assert_eq!(
        mask.repr().element().as_int().expect("an i1 lane").bits(),
        1,
        "a float compare still yields an i1 mask"
    );
    let ir = module.ir_text();
    assert!(
        ir.contains("fcmp olt <4 x float>"),
        "the ordered predicate must reach the IR; got:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_insert_element_then_extract_element_round_trips_the_lane() {
    let ctx = Context::new();
    let (module, builder, f) = vec_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();
    let (a, _) = int_params(f);
    let lane = i32t.const_bits(2, SignFill::Zeroed);

    let widened = fb
        .insert_element(a, i32t.const_bits(42, SignFill::Zeroed), lane, "ins")
        .expect("a scalar of the element type goes into a lane");
    let read_back = fb
        .extract_element(widened, lane, "ext")
        .expect("the same lane reads back");
    fb.ret(None).expect("terminate");

    assert_eq!(
        widened.repr().lanes(),
        4,
        "insertelement preserves the vector's lane count"
    );
    assert_eq!(
        read_back.as_int().expect("an integer lane").bits(),
        32,
        "extractelement yields the ELEMENT type, not the vector"
    );
    let ir = module.ir_text();
    assert!(ir.contains("insertelement"), "got:\n{ir}");
    assert!(ir.contains("extractelement"), "got:\n{ir}");
    assert_valid!(module);
}

#[test]
fn test_shuffle_vector_interleaves_lanes_from_both_operands() {
    let ctx = Context::new();
    let (module, builder, f) = vec_fn_fixture(&ctx);
    let types = ctx.types();
    let i32t = types.int(IntBits::B32);
    let fb = builder.ir();
    let (a, b) = int_params(f);
    // The mask indexes the two operands as one 8-lane sequence: 0..3 select
    // from `a`, 4..7 from `b`. Every operand is constant, so LLVM folds the
    // four writes into the constant vector `shufflevector` demands.
    let mut mask = types.vector(i32t, 4).expect("i32 is a lane type").undef();
    for (lane, pick) in [0, 4, 1, 5].into_iter().enumerate() {
        mask = fb
            .insert_element(
                mask,
                i32t.const_bits(pick, SignFill::Zeroed),
                i32t.const_bits(lane as u64, SignFill::Zeroed),
                "mask",
            )
            .expect("a constant i32 into a constant <4 x i32>");
    }

    let shuffled = fb
        .shuffle_vector(a, b, mask, "sh")
        .expect("a constant i32 mask over two <4 x i32> operands");
    fb.ret(None).expect("terminate");

    assert_eq!(
        shuffled.repr().lanes(),
        4,
        "the result's lane count is the MASK's, not the operands'"
    );
    let ir = module.ir_text();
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
    let ctx = Context::new();
    let module = ctx.open_module("t");
    let types = ctx.types();
    let i32t = types.int(IntBits::B32);
    let f32t = types.float(FloatBits::B32);
    let iv = types.vector(i32t, 4).expect("i32 lanes").const_zero();
    let fv = types.vector(f32t, 4).expect("float lanes").const_zero();
    let idx = i32t.const_zero();
    // Deliberately never positioned.
    let builder = ctx.open_builder();
    let fb = builder.ir();

    let results = [
        fb.vector_int_compare(IntCmp::Eq, iv, iv, "a").err(),
        fb.vector_float_compare(FloatCmp::Eq, fv, fv, "b").err(),
        fb.insert_element(iv, i32t.const_zero(), idx, "c").err(),
        fb.extract_element(iv, idx, "d").err(),
        fb.shuffle_vector(iv, iv, iv, "e").err(),
    ];

    for r in results {
        assert!(
            matches!(r, Some(IrError::Builder(_))),
            "an unpositioned builder must refuse the op, got {r:?}"
        );
    }
    let ir = module.ir_text();
    assert!(!ir.contains("icmp"), "nothing may have been emitted:\n{ir}");
}
