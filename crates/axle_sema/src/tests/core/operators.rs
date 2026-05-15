//! Binary / arithmetic / logical / string-concat / complex expressions.
//!
//! Extracted from the legacy `tests/core.rs` (1294 L) — same
//! tests, organized thematically.

use super::super::analyze_code;

// ============ BINARY OPERATOR TESTS ============

#[test]
fn test_binary_arithmetic_operators() {
    assert!(analyze_code("fn main() : void { let a : auto = 1 + 2; let b : auto = 3 - 4; let c : auto = 5 * 6; let d : auto = 7 / 8; let e : auto = 9 % 10; }").is_ok());
}

#[test]
fn test_binary_comparison_operators() {
    assert!(analyze_code("fn main() : void { let a : auto = 1 == 2; let b : auto = 3 != 4; let c : auto = 5 < 6; let d : auto = 7 > 8; let e : auto = 9 <= 10; let f : auto = 11 >= 12; }").is_ok());
}

#[test]
fn test_binary_logical_operators() {
    assert!(analyze_code(
        "fn main() : void { let a : auto = true && false; let b : auto = true || false; }"
    )
    .is_ok());
}

#[test]
fn test_logical_operators_require_bool() {
    let result = analyze_code("fn main() : void { let x : auto = 1 && 2; }");
    assert!(result.is_err());
}

// ============ EXPRESSION TESTS ============

#[test]
fn test_nested_arithmetic() {
    assert!(analyze_code("fn main() : void { let x : auto = (1 + 2) * (3 - 4); }").is_ok());
}

#[test]
fn test_ternary_expression() {
    assert!(analyze_code("fn main() : void { let x : auto = true ? 1 : 2; }").is_ok());
}

#[test]
fn test_ternary_condition_must_be_bool() {
    let result = analyze_code("fn main() : void { let x : auto = 42 ? 1 : 2; }");
    assert!(result.is_err());
}

// ============ STRING CONCATENATION TESTS ============

#[test]
fn test_string_plus_string_concat() {
    assert!(analyze_code("fn main() : void { let s : auto = \"hello\" + \"world\"; }").is_ok());
}

#[test]
fn test_string_plus_number_auto_cast() {
    // String + number should auto-cast to String
    assert!(analyze_code("fn main() : void { let s : auto = \"number: \" + 42; }").is_ok());
}

#[test]
fn test_number_plus_string_auto_cast() {
    // number + String should auto-cast to String
    assert!(analyze_code("fn main() : void { let s : auto = 42 + \" is the answer\"; }").is_ok());
}

#[test]
fn test_number_plus_number_addition() {
    assert!(analyze_code("fn main() : void { let n : auto = 10 + 20; }").is_ok());
}

#[test]
fn test_float_plus_float_addition() {
    assert!(analyze_code("fn main() : void { let n : auto = 1.5 + 2.5; }").is_ok());
}

// ============ BINARY OPERATOR TESTS ============

#[test]
fn test_bitwise_and_integers() {
    assert!(analyze_code("fn main() : void { let n : auto = 5 & 3; }").is_ok());
}

#[test]
fn test_bitwise_or_integers() {
    assert!(analyze_code("fn main() : void { let n : auto = 5 | 3; }").is_ok());
}

#[test]
fn test_bitwise_xor_integers() {
    assert!(analyze_code("fn main() : void { let n : auto = 5 ^ 3; }").is_ok());
}

#[test]
fn test_shift_left() {
    assert!(analyze_code("fn main() : void { let n : auto = 5 << 2; }").is_ok());
}

#[test]
fn test_shift_right() {
    assert!(analyze_code("fn main() : void { let n : auto = 20 >> 2; }").is_ok());
}

#[test]
fn test_range_operator() {
    assert!(analyze_code("fn main() : void { for i in 0..10 { Console.println(i); } }").is_ok());
}

#[test]
fn test_range_inclusive_operator() {
    assert!(analyze_code("fn main() : void { for i in 0..=10 { Console.println(i); } }").is_ok());
}

// ============ COMPLEX EXPRESSION TESTS ============

#[test]
fn test_nested_function_calls() {
    assert!(analyze_code(
        "fn add(a : i32, b : i32) : i32 { return a + b; } \
             fn main() : void { let n : auto = add(add(1, 2), add(3, 4)); }"
    )
    .is_ok());
}

#[test]
fn test_ternary_same_types() {
    assert!(analyze_code("fn main() : void { let n : auto = true ? 10 : 20; }").is_ok());
}

#[test]
fn test_ternary_incompatible_types() {
    let result = analyze_code("fn main() : void { let x : auto = true ? \"hello\" : 42; }");
    assert!(result.is_err());
}

#[test]
fn test_ternary_non_bool_condition() {
    let result = analyze_code("fn main() : void { let x : auto = 42 ? 1 : 2; }");
    assert!(result.is_err());
}

#[test]
fn test_logical_and() {
    assert!(analyze_code("fn main() : void { let b : auto = true && false; }").is_ok());
}

#[test]
fn test_logical_or() {
    assert!(analyze_code("fn main() : void { let b : auto = true || false; }").is_ok());
}

#[test]
fn test_logical_not() {
    assert!(analyze_code("fn main() : void { let b : auto = !true; }").is_ok());
}
