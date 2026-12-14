//! IR-text guards of the lane-wise operators the vector rewrite builds: a loop
//! that negates a float is a vector `fneg`, so `+0.0` becomes `-0.0` as it does
//! one element at a time, and a loop that shifts by one count is a vector shift
//! whose kind follows the lane's signedness.
//!
//! The module read is the one Axle emits (`emit_ir_raw_for_cpu`), for the
//! baseline x86-64 CPU so the lane counts sema plans are the same on every build
//! machine; the optimised module would show what LLVM made of it, not what the
//! rewrite built.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw_for_cpu, function_body, workspace_root};

/// A float negation over `f32`, `f64` and `i32` lanes.
const NEGATION: &str =
    "tests/samples/compile_pass/simd/autovec_float_negation_vs_scalar_agree.axle";

/// Shifts by a literal, by a count held in a parameter, and a right shift beside a left one.
const SHIFTS: &str = "tests/samples/compile_pass/simd/autovec_shift_vs_scalar_agree.axle";

/// Every lane width, signed and unsigned, shifted and negated, against its scalar twin.
const EXHAUSTIVE: &str =
    "tests/samples/compile_pass/simd/autovec_lane_operators_exhaustive_vs_scalar_agree.axle";

/// The CPU whose 128-bit registers fix the lane counts the guards read.
const BASELINE_CPU: &str = "x86-64";

fn raw_ir(sample: &str) -> String {
    let path = workspace_root().join(sample);
    emit_ir_raw_for_cpu(&path, OptLevel::O1, Some(BASELINE_CPU))
        .unwrap_or_else(|e| panic!("{sample} must compile: {e:?}"))
}

#[test]
fn test_float_negation_loop_is_a_vector_fneg() {
    let ir = raw_ir(NEGATION);

    for (function, vector) in [
        ("negateVector", "fneg <4 x float>"),
        ("negateVectorWide", "fneg <2 x double>"),
    ] {
        let body = function_body(&ir, function);
        assert!(
            body.contains(vector),
            "`{function}` must negate whole vectors with `{vector}`:\n{body}"
        );
    }
}

#[test]
fn test_float_negation_is_never_a_subtraction_from_zero() {
    let ir = raw_ir(NEGATION);
    let body = function_body(&ir, "negateVector");

    assert!(
        !body.contains("fsub <4 x float> zeroinitializer"),
        "`0.0 - x` answers `+0.0` for a `+0.0` lane, which `-x` does not:\n{body}"
    );
}

#[test]
fn test_integer_negation_loop_stays_a_vector() {
    let ir = raw_ir(NEGATION);
    let body = function_body(&ir, "negateIntegerVector");

    assert!(
        body.contains("<4 x i32>"),
        "the integer negation must stay vectorised:\n{body}"
    );
}

#[test]
fn test_shift_loops_are_vector_shifts_of_the_lane_signedness() {
    let ir = raw_ir(SHIFTS);

    for (function, shift) in [
        ("shiftRightVector", "ashr <4 x i32>"),
        ("shiftRightLogicalVector", "lshr <4 x i32>"),
        ("shiftLeftVector", "shl <4 x i32>"),
        ("shiftUnsignedVector", "lshr <4 x i32>"),
    ] {
        let body = function_body(&ir, function);
        assert!(
            body.contains(shift),
            "`{function}` must shift whole vectors with `{shift}`:\n{body}"
        );
    }
}

#[test]
fn test_shift_by_a_parameter_count_shifts_whole_vectors() {
    let ir = raw_ir(SHIFTS);
    let body = function_body(&ir, "shiftByCountVector");

    for shift in ["shl <4 x i32>", "lshr <4 x i32>"] {
        assert!(
            body.contains(shift),
            "a rotation by a count the loop does not change must use `{shift}`:\n{body}"
        );
    }
}

/// One lane type of the exhaustive sample: its spelling, its width in bits, and
/// whether its right shift is arithmetic.
struct LaneType {
    name: &'static str,
    bits: u32,
    signed: bool,
}

const INTEGER_LANES: [LaneType; 8] = [
    LaneType {
        name: "i8",
        bits: 8,
        signed: true,
    },
    LaneType {
        name: "i16",
        bits: 16,
        signed: true,
    },
    LaneType {
        name: "i32",
        bits: 32,
        signed: true,
    },
    LaneType {
        name: "i64",
        bits: 64,
        signed: true,
    },
    LaneType {
        name: "u8",
        bits: 8,
        signed: false,
    },
    LaneType {
        name: "u16",
        bits: 16,
        signed: false,
    },
    LaneType {
        name: "u32",
        bits: 32,
        signed: false,
    },
    LaneType {
        name: "u64",
        bits: 64,
        signed: false,
    },
];

/// Bits of the baseline register, which the lane count divides.
const REGISTER_BITS: u32 = 128;

impl LaneType {
    /// The vector type the baseline plan gives this lane.
    fn vector(&self) -> String {
        format!("<{} x i{}>", REGISTER_BITS / self.bits, self.bits)
    }

    /// The instruction a right shift of this lane lowers to.
    fn right_shift(&self) -> &'static str {
        match self.signed {
            true => "ashr",
            false => "lshr",
        }
    }
}

/// Asserts `body` holds `op` over `vector`, naming the function if it does not.
fn assert_vector_op(body: &str, function: &str, op: &str, vector: &str) {
    let wanted = format!("{op} {vector}");
    assert!(
        body.contains(&wanted),
        "`{function}` must run on whole vectors with `{wanted}`:\n{body}"
    );
}

#[test]
fn test_every_lane_width_shifts_whole_vectors_by_a_literal() {
    let ir = raw_ir(EXHAUSTIVE);

    for lane in &INTEGER_LANES {
        let vector = lane.vector();
        let last = lane.bits - 1;

        for count in [1, last] {
            let left = format!("shl{count}_{}_v", lane.name);
            assert_vector_op(function_body(&ir, &left), &left, "shl", &vector);

            let right = format!("shr{count}_{}_v", lane.name);
            assert_vector_op(
                function_body(&ir, &right),
                &right,
                lane.right_shift(),
                &vector,
            );

            if lane.signed {
                let logical = format!("ushr{count}_{}_v", lane.name);
                assert_vector_op(function_body(&ir, &logical), &logical, "lshr", &vector);
            }
        }
    }
}

#[test]
fn test_every_lane_width_combines_shifts_in_one_expression() {
    let ir = raw_ir(EXHAUSTIVE);

    for lane in &INTEGER_LANES {
        let vector = lane.vector();
        let function = format!("mix_{}_v", lane.name);
        let body = function_body(&ir, &function);

        assert_vector_op(body, &function, "shl", &vector);
        assert_vector_op(body, &function, lane.right_shift(), &vector);
    }
}

#[test]
fn test_a_rotation_by_a_parameter_count_holds_on_every_unsigned_width() {
    let ir = raw_ir(EXHAUSTIVE);

    for lane in INTEGER_LANES.iter().filter(|lane| !lane.signed) {
        let vector = lane.vector();
        let function = format!("count_{}_v", lane.name);
        let body = function_body(&ir, &function);

        assert_vector_op(body, &function, "shl", &vector);
        assert_vector_op(body, &function, "lshr", &vector);
    }
}

#[test]
fn test_every_signed_and_float_lane_negates_whole_vectors() {
    let ir = raw_ir(EXHAUSTIVE);

    for (function, vector) in [
        ("neg_f32_v", "<4 x float>"),
        ("neg_f64_v", "<2 x double>"),
        ("negprod_f32_v", "<4 x float>"),
        ("negprod_f64_v", "<2 x double>"),
        ("negsel_f64_v", "<2 x double>"),
    ] {
        assert_vector_op(function_body(&ir, function), function, "fneg", vector);
    }

    for (function, vector) in [
        ("negneg_f32_v", "<4 x float>"),
        ("negneg_f64_v", "<2 x double>"),
    ] {
        let body = function_body(&ir, function);
        assert!(
            body.contains(vector) && !body.contains("fneg"),
            "`{function}` must fold a double negation away on whole vectors:\n{body}"
        );
    }

    for lane in INTEGER_LANES.iter().filter(|lane| lane.signed) {
        let function = format!("neg_{}_v", lane.name);
        let body = function_body(&ir, &function);
        let negation = format!("sub {} zeroinitializer", lane.vector());

        assert!(
            body.contains(&negation),
            "`{function}` must negate whole vectors with `{negation}`:\n{body}"
        );
    }
}
