//! A counting `while` bounded by call-site intervals is kept off the vectoriser.
//!
//! `hir_analyses::short_trip` turns the interval `range` and `nonneg_params`
//! prove for a loop's limit into a ceiling on its trip count, and stamps
//! `NoVectorize` when the ceiling is under the vector floor. Codegen turns the
//! stamp into `llvm.loop.vectorize.enable = false` on the back-edge, which is
//! what keeps LLVM from wrapping an eight-iteration multiply chain in a minimum
//! trip-count check, a vector body, a reduction and a scalar epilogue.
//!
//! The sample holds two copies of one loop, called with `x % 10` and with
//! `x % 100`. The wide copy is what gives the narrow one its meaning: a pass
//! that stamped every loop would pass the first assertion and fail the second.
//! Both read the property of the loop's own function, because the stdlib bodies
//! linked into the module carry loop metadata of their own.

use axle_common::abi::loop_hints::VECTORIZE_ENABLE;

use axle_codegen::OptLevel;

use super::support::{ir_at, loop_properties_in, raw_ir_at};

const SAMPLE: &str =
    "tests/samples/compile_pass/optimize/short_trip_interval_bound_novectorize.axle";

/// The property node a loop kept off the vectoriser carries.
fn vectorize_off() -> String {
    format!("!{{!\"{VECTORIZE_ENABLE}\", i1 false}}")
}

/// A limit in `[0, 9]` bounds the loop to eight iterations.
#[test]
fn test_short_trip_vectorize_is_disabled_on_a_loop_bounded_by_a_small_interval() {
    let ir = raw_ir_at(SAMPLE, OptLevel::O3);
    let properties = loop_properties_in(&ir, "triangle_short");

    assert!(
        properties.contains(&vectorize_off()),
        "the loop of a limit proven in [0, 9] must carry {}; it carries {properties:?}:\n{ir}",
        vectorize_off()
    );
}

/// A limit in `[0, 99]` leaves the loop to the back end.
#[test]
fn test_short_trip_vectorize_is_left_alone_on_a_loop_bounded_by_a_wide_interval() {
    let ir = raw_ir_at(SAMPLE, OptLevel::O3);
    let properties = loop_properties_in(&ir, "triangle_long");

    assert!(
        !properties.contains(&vectorize_off()),
        "the loop of a limit proven only in [0, 99] must not carry {}; it carries {properties:?}:\n{ir}",
        vectorize_off()
    );
}

/// The bench `euler34_digit_factorials` is the shape this pass exists for: its
/// `factorial` loop runs at most eight times, so at `-O3` it is unrolled by
/// eight and stays scalar. Runtime unrolling leaves a loop for the iterations
/// that do not fill an unrolled body, and that remainder must keep the hint: the
/// pass pipeline's closing `loop-vectorize` would otherwise turn it into a
/// `<4 x i32>` epilogue with a reduction.
#[test]
fn test_short_trip_unroll_remainder_of_a_scalar_loop_is_not_vectorised() {
    let ir = ir_at(
        "tests/bench/euler/euler34_digit_factorials/euler34_digit_factorials.axle",
        OptLevel::O3,
    );
    assert!(
        !ir.contains("vector.body"),
        "the remainder of a loop kept off the vectoriser must stay scalar:
{ir}"
    );
}
