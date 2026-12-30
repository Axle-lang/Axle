//! What a top-level `const` folds to, read off programs the real front end
//! produced.
//!
//! The cases pin the two claims the folder makes: a constant takes the value a
//! local binding of the same expression would have at run time (its operands
//! keep their own types, the slot is reached by the binding's own rule, an
//! `f32` is held at single precision, a shift wraps), and one mistake is one
//! diagnostic.

use axle_hir_core::ty::HirType;

use axle_hir::program::{HirConstValue, HirGlobal, HirProgram};

use super::analyze_code;
use crate::error::ErrorCode;

const MAIN: &str = "fn main() : i32 { return 0; }\n";

/// The global `name`, with the type and value it folded to.
fn global<'a>(program: &'a HirProgram, name: &str) -> &'a HirGlobal {
    program
        .globals
        .iter()
        .find(|global| global.name == name)
        .unwrap_or_else(|| panic!("no global named `{name}`"))
}

fn analyse(declarations: &str) -> HirProgram {
    analyze_code(&format!("{declarations}{MAIN}")).expect("the constants fold")
}

fn errors_of(declarations: &str) -> Vec<crate::error::SemanticError> {
    analyze_code(&format!("{declarations}{MAIN}")).expect_err("the constants are refused")
}

/// **Typed operands divide at their own type**: `A / B` over two `i32`
/// constants is the integer quotient, widened into the `f64` slot afterwards.
#[test]
fn test_const_quotient_of_two_i32_constants_divides_as_integers() {
    let program = analyse("const A : i32 = 7;\nconst B : i32 = 2;\nconst HALF : f64 = A / B;\n");
    let half = global(&program, "HALF");
    assert_eq!(half.ty, HirType::F64);
    assert!(
        matches!(half.init, HirConstValue::Float(f) if f == 3.0),
        "{:?}",
        half.init
    );
}

/// **`~` complements within the operand's width**, not the slot's: `~U` over a
/// `u32` is `4294967290` in a `u64` slot, not `-6`.
#[test]
fn test_const_bit_not_of_a_u32_constant_complements_at_32_bits() {
    let program = analyse("const U : u32 = 5;\nconst WIDE : u64 = ~U;\n");
    let wide = global(&program, "WIDE");
    assert_eq!(wide.ty, HirType::U64);
    assert!(
        matches!(wide.init, HirConstValue::Int(4_294_967_290)),
        "{:?}",
        wide.init
    );
}

/// **A bare literal beside a float slot stays an integer under an operator**,
/// as in `let x : f64 = 7 / 2`.
#[test]
fn test_const_integer_literals_under_an_operator_ignore_a_float_slot() {
    let program = analyse("const HALF : f64 = 7 / 2;\nconst EXACT : f64 = 7 / 2.0;\n");
    assert!(matches!(global(&program, "HALF").init, HirConstValue::Float(f) if f == 3.0));
    assert!(matches!(global(&program, "EXACT").init, HirConstValue::Float(f) if f == 3.5));
}

/// **An `f32` constant is the `f32` nearest its value**, through a literal and
/// through an operation, and widens into an `f64` at that value.
#[test]
fn test_const_f32_is_held_at_single_precision() {
    let program = analyse(
        "const A : f32 = 16777217.0;\n\
         const WIDE : f64 = A;\n\
         const SAME : bool = A == 16777216.0;\n\
         const P : f32 = 0.1;\n\
         const Q : f32 = 0.2;\n\
         const SUM : f64 = P + Q;\n",
    );
    assert!(matches!(global(&program, "WIDE").init, HirConstValue::Float(f) if f == 16_777_216.0));
    assert!(matches!(
        global(&program, "SAME").init,
        HirConstValue::Bool(true)
    ));
    let single = f64::from(0.1_f32 + 0.2_f32);
    assert!(
        matches!(global(&program, "SUM").init, HirConstValue::Float(f) if f == single),
        "{:?}",
        global(&program, "SUM").init
    );
}

/// **A comparison is not an integer**: the result type is checked against the
/// slot like any other value, and reported once.
#[test]
fn test_const_comparison_into_an_integer_slot_is_one_mismatch() {
    let errors = errors_of("const X : i32 = 1 < 2;\n");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, ErrorCode::E0001);
}

/// **A cycle is one diagnostic**, not the cycle plus a mismatch from the
/// placeholder the failed read left behind.
#[test]
fn test_const_that_reads_itself_is_one_diagnostic() {
    let errors = errors_of("const A = A + 1;\n");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, ErrorCode::E0720);
}

/// **An undefined name under an operator is one diagnostic**, and names the
/// constant that read it.
#[test]
fn test_const_divided_by_an_undefined_name_is_one_diagnostic() {
    let errors = errors_of("const X : i32 = 10 / UNDEFINED;\n");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, ErrorCode::E0720);
    assert!(
        errors[0].message.contains("`X`") && errors[0].message.contains("`UNDEFINED`"),
        "{}",
        errors[0].message
    );
}

/// **A function is not a constant**, and the diagnostic says which constant
/// read it rather than naming the function as the thing left uninitialised.
#[test]
fn test_const_reading_a_function_names_the_reader() {
    let errors = errors_of("fn f() : i32 { return 1; }\nconst X : i32 = f;\n");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].message.contains("`X`") && errors[0].message.contains("`f`"));
}

/// **`MIN / -1` is the division overflow**, not a generic out-of-range value.
#[test]
fn test_const_min_divided_by_minus_one_is_the_division_overflow() {
    let errors = errors_of("const M : i32 = -2147483648;\nconst X : i32 = M / -1;\n");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].message.contains("smallest integer by -1"),
        "{}",
        errors[0].message
    );
}

/// The one diagnostic `declarations` produces, which must be of `code`.
fn only_error(declarations: &str, code: ErrorCode) -> crate::error::SemanticError {
    let mut errors = errors_of(declarations);
    assert_eq!(errors.len(), 1, "{errors:?}");
    let error = errors.remove(0);
    assert_eq!(error.code, code, "{error:?}");
    error
}

/// The value `name` folded to, as an integer.
fn int_of(program: &HirProgram, name: &str) -> i128 {
    match global(program, name).init {
        HirConstValue::Int(value) => value,
        ref other => panic!("`{name}` folded to {other:?}, not an integer"),
    }
}

/// **A value that does not fit is one diagnostic**, not the overflow plus a
/// second report from the operator above it.
#[test]
fn test_const_overflowing_literal_under_operator_is_one_diagnostic() {
    only_error("const A : i8 = 200 + 1;\n", ErrorCode::E0001);
    only_error("const U : u8 = 5;\nconst B = U + 300;\n", ErrorCode::E0001);
}

/// **A `bool` under an integer operator is one diagnostic**, about the
/// operands, not a mismatch followed by a non-constant report.
#[test]
fn test_const_bool_literal_under_int_operator_is_one_diagnostic() {
    only_error("const X : i32 = true + 1;\n", ErrorCode::E0001);
}

/// **A constant that failed is silent for its readers**: it registers no live
/// value for the next constant to fold, or to be accepted, in its place.
#[test]
fn test_const_reading_a_mismatched_constant_is_silent() {
    let source = "const X : i32 = 1.5;\nconst Y = X + 1;\nconst Z : i32 = X;\n";
    only_error(source, ErrorCode::E0001);
}

/// **An uninitialised constant is one diagnostic**, whatever its type: the
/// constant that multiplies it reports nothing.
#[test]
fn test_const_reading_an_uninitialised_float_constant_is_one_diagnostic() {
    only_error("const A : f64;\nconst B = A * 2.0;\n", ErrorCode::E0720);
}

/// **Operands that cannot meet are reported as operands**: the message names
/// the operator and both types and does not claim a declaration that is not
/// there.
#[test]
fn test_const_operand_mismatch_message_does_not_mention_a_declaration() {
    let error = only_error("const X = 'a' + 1;\n", ErrorCode::E0001);
    assert!(!error.message.contains("declared"), "{}", error.message);
    assert!(error.message.contains("`+`"), "{}", error.message);
}

/// **A constant is carried into its slot by a local binding's rule**: `u32`
/// reaches the wider `i64`, because every `u32` value fits it.
#[test]
fn test_const_unsigned_into_a_wider_signed_slot_is_accepted() {
    let program = analyse("const U : u32 = 5;\nconst WIDE : i64 = U;\n");
    let wide = global(&program, "WIDE");
    assert_eq!(wide.ty, HirType::I64);
    assert!(
        matches!(wide.init, HirConstValue::Int(5)),
        "{:?}",
        wide.init
    );
}

/// **A lossy crossing of signedness is still refused**: `u64` does not reach
/// `i64`, because its upper half has no `i64` value.
#[test]
fn test_const_unsigned_into_a_same_width_signed_slot_is_refused() {
    only_error(
        "const U : u64 = 5;\nconst SAME : i64 = U;\n",
        ErrorCode::E0001,
    );
}

/// **A literal wider than its partner keeps its own type**, whichever way it
/// is written: `BASE * 1099511627776` and `BASE * (1099511627776 + 0)` meet
/// `BASE` at `i64`, as the same expression does in a `let`.
#[test]
fn test_const_literal_spellings_beside_an_i32_agree() {
    let program = analyse(
        "const BASE : i32 = 8;\n\
         const PLAIN : i64 = BASE * 1099511627776;\n\
         const GROUPED : i64 = BASE * (1099511627776 + 0);\n",
    );
    let expected = 8 * 1_099_511_627_776;
    assert_eq!(int_of(&program, "PLAIN"), expected);
    assert_eq!(int_of(&program, "GROUPED"), expected);
}

/// **A literal beside an unsigned operand takes its type**, a literal-only
/// subtree included: `U + (200 + 100)` is a `u8` operation that overflows.
#[test]
fn test_const_literal_only_subtree_beside_an_unsigned_takes_its_type() {
    let program = analyse("const U : u8 = 5;\nconst V : u8 = U + (100 + 100);\n");
    assert_eq!(int_of(&program, "V"), 205);
    only_error(
        "const U : u8 = 5;\nconst V = U + (200 + 100);\n",
        ErrorCode::E0001,
    );
}

/// **`~` over a literal in a float slot complements as an integer**, as the
/// local `let m : f64 = ~0;` does: `-1`, then widened into the slot.
#[test]
fn test_const_bit_not_of_a_literal_in_a_float_slot_complements_as_integer() {
    let program = analyse("const M : f64 = ~0;\n");
    let folded = global(&program, "M");
    assert_eq!(folded.ty, HirType::F64);
    assert!(
        matches!(folded.init, HirConstValue::Float(f) if f == -1.0),
        "{:?}",
        folded.init
    );
}

/// **A left shift is held to its type**, as `+` is: `1 << 31` is one more than the
/// greatest `i32`, where `-1 << 31` is the least.
#[test]
fn test_const_shift_left_past_the_type_is_one_diagnostic() {
    only_error("const TOP : i32 = 1 << 31;\n", ErrorCode::E0001);

    let program = analyse("const LEAST : i32 = -1 << 31;\nconst HIGH : u32 = 1 << 31;\n");
    assert_eq!(int_of(&program, "LEAST"), i128::from(i32::MIN));
    assert_eq!(int_of(&program, "HIGH"), 1 << 31);
}

/// **A shift count outside the width is refused**, as it is for a literal count
/// at run time.
#[test]
fn test_const_shift_count_past_the_width_is_one_diagnostic() {
    only_error("const X : i32 = 1 << 32;\n", ErrorCode::E0001);
}

/// **`>>` replicates the sign, `>>>` fills with zero**: over an `i32`, `-1 >> 1`
/// is `-1` and `-1 >>> 1` is `i32::MAX`.
#[test]
fn test_const_unsigned_shift_right_of_negative_folds() {
    let program = analyse("const ARITHMETIC : i32 = -1 >> 1;\nconst LOGICAL : i32 = -1 >>> 1;\n");
    assert_eq!(int_of(&program, "ARITHMETIC"), -1);
    assert_eq!(int_of(&program, "LOGICAL"), i128::from(i32::MAX));
}

/// **A file-scope `var` is not a constant**: reading it is one E0720, from
/// either side of the reader.
#[test]
fn test_const_reading_a_mutable_global_is_one_diagnostic() {
    only_error(
        "var COUNTER : i32 = 1;\nconst NEXT : i32 = COUNTER + 1;\n",
        ErrorCode::E0720,
    );
    only_error(
        "const NEXT : i32 = COUNTER + 1;\nvar COUNTER : i32 = 1;\n",
        ErrorCode::E0720,
    );
}
