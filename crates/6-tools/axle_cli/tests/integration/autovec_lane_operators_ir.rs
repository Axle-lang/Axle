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

/// Comparisons against a literal, in every lane type, against their scalar twins.
const COMPARISON_LITERALS: &str =
    "tests/samples/compile_pass/simd/autovec_comparison_literal_vs_scalar_agree.axle";

/// Remainders by a literal, in every lane type, against their scalar twins.
const REMAINDER_LITERALS: &str =
    "tests/samples/compile_pass/simd/autovec_remainder_literal_vs_scalar_agree.axle";

/// Conversions between integer and float lanes, against their scalar twins.
const FLOAT_CONVERSIONS: &str =
    "tests/samples/compile_pass/simd/autovec_float_conversion_vs_scalar_agree.axle";

/// Loops whose constants are written `lit as T`.
const CONVERTED_LITERALS: &str =
    "tests/samples/compile_pass/simd/autovec_converted_literal_vs_scalar_agree.axle";

/// Tests joined by `&&`, `||` and `!`, in every statement form that takes one.
const LOGICAL_SELECTS: &str =
    "tests/samples/compile_pass/simd/autovec_logical_select_vs_scalar_agree.axle";

/// Tests bound to a `bool` the body names, read by later conditions.
const NAMED_MASKS: &str = "tests/samples/compile_pass/simd/autovec_named_mask_vs_scalar_agree.axle";

/// The loops of [`NAMED_MASKS`] that must run on whole vectors.
const NAMED_MASK_LOOPS: [&str; 12] = [
    "namedVector",
    "reusedVector",
    "conjunctionVector",
    "disjunctionVector",
    "negatedVector",
    "joinedVector",
    "negatedThenJoinedVector",
    "guardedStoreVector",
    "floatNamedVector",
    "floatNegatedVector",
    "floatConjunctionVector",
    "boundBeforeStoreVector",
];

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

#[test]
fn test_compound_shift_loops_are_vector_shifts_of_the_lane_signedness() {
    let ir = raw_ir(SHIFTS);

    for (function, shift) in [
        ("shiftInPlaceRightVector", "ashr <4 x i32>"),
        ("shiftInPlaceLogicalVector", "lshr <4 x i32>"),
        ("shiftInPlaceLeftByCountVector", "shl <4 x i32>"),
    ] {
        let body = function_body(&ir, function);
        assert!(
            body.contains(shift),
            "the in-place form of `{function}` must shift whole vectors with `{shift}`:\n{body}"
        );
    }
}

/// Every function of the logical-select sample whose tests the rewrite selects.
const LOGICAL_SELECT_LOOPS: [&str; 15] = [
    "andVector",
    "orVector",
    "notVector",
    "notAndVector",
    "threeVector",
    "mixedVector",
    "orOfAndsVector",
    "ifElseVector",
    "elseIfVector",
    "matchFlagVector",
    "clampVector",
    "rangeVector",
    "floatAndVector",
    "floatOrVector",
    "floatNotEqVector",
];

#[test]
fn test_logical_tests_select_whole_vectors() {
    let ir = raw_ir(LOGICAL_SELECTS);

    for function in LOGICAL_SELECT_LOOPS {
        let body = function_body(&ir, function);
        assert!(
            body.contains("select <4 x i1>"),
            "the tests of `{function}` must choose between whole vectors:\n{body}"
        );
    }
}

#[test]
fn test_a_conjunction_joins_its_masks_under_one_select() {
    let ir = raw_ir(LOGICAL_SELECTS);
    let body = function_body(&ir, "threeVector");
    let selects = body.matches("select <4 x i1>").count();
    let joins = body.matches("and <4 x i32>").count();

    assert_eq!(
        selects, 1,
        "three clauses are one mask and one select, not nested selects:\n{body}"
    );
    assert!(joins >= 2, "three masks are joined by two `and`s:\n{body}");
}

#[test]
fn test_named_masks_select_whole_vectors() {
    let ir = raw_ir(NAMED_MASKS);

    for function in NAMED_MASK_LOOPS {
        let body = function_body(&ir, function);
        assert!(
            body.contains("select <4 x i1>"),
            "the conditions of `{function}` must choose between whole vectors:\n{body}"
        );
    }
}

/// A mask read twice is computed once: the comparison is bound to a local, not
/// rebuilt where each condition reads it.
#[test]
fn test_a_named_mask_read_twice_is_compared_once() {
    let ir = raw_ir(NAMED_MASKS);
    let body = function_body(&ir, "reusedVector");
    let comparisons = body.matches("icmp sgt <4 x i32>").count();

    assert_eq!(
        comparisons, 1,
        "the named mask is one comparison however often it is read:\n{body}"
    );
}

#[test]
fn test_a_right_clause_that_alone_reads_a_buffer_stays_scalar() {
    let ir = raw_ir(LOGICAL_SELECTS);
    let body = function_body(&ir, "rightOnlyVector");

    assert!(
        !body.contains("<4 x i32>"),
        "the load only the right clause makes is one the scalar loop may never perform:\n{body}"
    );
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

impl LaneType {
    /// The prefix of the integer comparison of this lane's signedness.
    fn comparison(&self, relation: &str) -> String {
        let sign = match self.signed {
            true => "s",
            false => "u",
        };
        format!("icmp {sign}{relation}")
    }
}

#[test]
fn test_a_comparison_against_a_literal_runs_on_whole_vectors_in_every_lane_type() {
    let ir = raw_ir(COMPARISON_LITERALS);

    for lane in &INTEGER_LANES {
        let vector = lane.vector();

        // `<=` and `>=` are the negation of the opposite strict relation, with the
        // select's arms swapped: one comparison per lane, not two and an `or`.
        for (name, relation) in [("lt", "lt"), ("le", "gt"), ("gt", "gt"), ("ge", "lt")] {
            let function = format!("{name}_{}_v", lane.name);
            let wanted = format!("{} {vector}", lane.comparison(relation));
            let body = function_body(&ir, &function);

            assert!(
                body.contains(&wanted),
                "`{function}` must compare whole vectors with `{wanted}`:\n{body}"
            );
        }

        for name in ["eq", "ne"] {
            let function = format!("{name}_{}_v", lane.name);
            let wanted = format!("icmp {name} {vector}");
            let body = function_body(&ir, &function);

            assert!(
                body.contains(&wanted),
                "`{function}` must compare whole vectors with `{wanted}`:\n{body}"
            );
        }
    }
}

#[test]
fn test_a_float_literal_a_single_precision_lane_holds_exactly_compares_whole_vectors() {
    let ir = raw_ir(COMPARISON_LITERALS);

    for function in [
        "lt_half_f32_v",
        "le_half_f32_v",
        "eq_half_f32_v",
        "gt_neg_half_f32_v",
    ] {
        let body = function_body(&ir, function);

        assert!(
            body.contains("fcmp") && body.contains("<4 x float>"),
            "`{function}` must compare `<4 x float>` lanes:\n{body}"
        );
    }
}

/// `0.1` rounds in `f32`: the comparison stays in `f64`, and the loop stays
/// scalar rather than answering a different question in single precision.
#[test]
fn test_a_float_literal_a_single_precision_lane_would_round_keeps_its_comparison() {
    let ir = raw_ir(COMPARISON_LITERALS);

    for function in [
        "le_tenth_f32_v",
        "lt_tenth_f32_v",
        "ge_tenth_f32_v",
        "eq_tenth_f32_v",
    ] {
        let body = function_body(&ir, function);

        assert!(
            !body.contains("fcmp olt <4 x float>")
                && !body.contains("fcmp ole <4 x float>")
                && !body.contains("fcmp oge <4 x float>")
                && !body.contains("fcmp oeq <4 x float>"),
            "`{function}` must not compare the rounded literal in single precision:\n{body}"
        );
    }
}

#[test]
fn test_a_selected_shift_and_a_selected_negation_run_on_whole_vectors() {
    let ir = raw_ir(EXHAUSTIVE);

    for lane in INTEGER_LANES.iter().filter(|lane| lane.signed) {
        let function = format!("select_{}_v", lane.name);
        let body = function_body(&ir, &function);

        assert_vector_op(body, &function, "shl", &lane.vector());
        assert_vector_op(body, &function, "lshr", &lane.vector());
    }

    assert_vector_op(
        function_body(&ir, "negsel_f32_v"),
        "negsel_f32_v",
        "fneg",
        "<4 x float>",
    );
}

#[test]
fn test_a_remainder_by_a_literal_runs_on_whole_vectors_in_every_lane_type() {
    let ir = raw_ir(REMAINDER_LITERALS);

    for lane in &INTEGER_LANES {
        let instruction = match lane.signed {
            true => "srem",
            false => "urem",
        };

        // `% 1` is folded to zero before any vector remainder is emitted, so there
        // is none to find; the sample still holds its answer.
        for literal in [3, 7, 8, 100] {
            let function = format!("rem{literal}_{}_v", lane.name);
            let body = function_body(&ir, &function);

            // A signed lane under 32 bits is widened by the language before the
            // remainder, so the instruction runs on `i32` lanes: what is held is
            // a whole-vector remainder, whatever its lane width.
            assert!(
                body.contains(&format!("{instruction} <")),
                "`{function}` must run a whole-vector `{instruction}`:\n{body}"
            );
        }
    }
}

/// What the vector conversion between two lane types is written as in the IR.
fn conversion_marker(from: &str, to: &str) -> String {
    let is_float = |name: &str| name.starts_with('f');
    let is_signed = |name: &str| name.starts_with('i');

    match (is_float(from), is_float(to)) {
        (false, true) => match is_signed(from) {
            true => "sitofp <".to_string(),
            false => "uitofp <".to_string(),
        },
        (true, true) => match from == "f32" {
            true => "fpext <".to_string(),
            false => "fptrunc <".to_string(),
        },
        (true, false) | (false, false) => {
            panic!("`{from}` to `{to}` has no packed float conversion to look for")
        }
    }
}

/// The vector spellings of every float conversion, any direction.
const VECTOR_CONVERSION_MARKERS: [&str; 6] = [
    "sitofp <",
    "uitofp <",
    "llvm.fptosi.sat.v",
    "llvm.fptoui.sat.v",
    "fpext <",
    "fptrunc <",
];

/// Whether the baseline target converts `from` to `to` with a packed instruction.
fn has_packed_conversion(from: &str, to: &str) -> bool {
    let bits: u32 = from[1..].parse().expect("a lane name ends in its width");

    match (from.starts_with('f'), to.starts_with('f')) {
        (true, true) => true,
        (true, false) => false,
        (false, true) => match from.starts_with('i') {
            true => bits <= 32,
            false => bits < 32,
        },
        (false, false) => true,
    }
}

fn conversion_pairs() -> Vec<(&'static str, &'static str)> {
    let mut pairs = Vec::new();

    for integer in INTEGER_LANES.iter().map(|lane| lane.name) {
        for float in ["f32", "f64"] {
            pairs.push((integer, float));
            pairs.push((float, integer));
        }
    }
    pairs.push(("f32", "f64"));
    pairs.push(("f64", "f32"));
    pairs
}

#[test]
fn test_a_conversion_with_a_packed_form_runs_on_whole_vectors() {
    let ir = raw_ir(FLOAT_CONVERSIONS);

    for (from, to) in conversion_pairs() {
        if !has_packed_conversion(from, to) {
            continue;
        }
        let function = format!("{from}_to_{to}_v");
        let body = function_body(&ir, &function);
        let marker = conversion_marker(from, to);

        assert!(
            body.contains(&marker),
            "`{function}` must convert whole vectors with `{marker}`:\n{body}"
        );
    }
}

/// A float into an integer saturates and a 64-bit integer has no packed
/// conversion: a vector loop of either would run one scalar conversion per
/// lane behind a vector prologue, so the loop must stay scalar.
#[test]
fn test_a_conversion_without_a_packed_form_stays_a_scalar_loop() {
    let ir = raw_ir(FLOAT_CONVERSIONS);

    for (from, to) in conversion_pairs() {
        if has_packed_conversion(from, to) {
            continue;
        }
        let function = format!("{from}_to_{to}_v");
        let body = function_body(&ir, &function);

        for marker in VECTOR_CONVERSION_MARKERS {
            assert!(
                !body.contains(marker),
                "`{function}` has no packed conversion and must stay scalar, found `{marker}`:\n{body}"
            );
        }
    }
}

/// `x * (2.0 as f32)` is `x * 2.0`: the conversion of a constant is a constant,
/// so the loop runs on whole vectors with no conversion left in it.
#[test]
fn test_a_converted_constant_is_a_constant_in_a_vector_loop() {
    let ir = raw_ir(CONVERTED_LITERALS);

    for (function, vector) in [
        ("scaleVector", "fmul <4 x float>"),
        ("tenthVector", "fadd <4 x float>"),
        ("offsetVector", "fsub <4 x float>"),
        ("narrowVector", "fptrunc <"),
    ] {
        let body = function_body(&ir, function);
        assert!(
            body.contains(vector),
            "`{function}` must run on whole vectors with `{vector}`:\n{body}"
        );
    }
}
