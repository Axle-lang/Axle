//! Binary / arithmetic / logical / string-concat / complex expressions.

use crate::tests::analyze_code;

// ============ BINARY OPERATOR TESTS ============

#[test]
fn test_binary_arithmetic_operators() {
    assert!(analyze_code("fn main() : void { let mut a = 1 + 2; let mut b = 3 - 4; let mut c = 5 * 6; let d = 7 / 8; let e = 9 % 10; }").is_ok());
}

#[test]
fn test_binary_comparison_operators() {
    assert!(analyze_code("fn main() : void { let mut a = 1 == 2; let mut b = 3 != 4; let mut c = 5 < 6; let d = 7 > 8; let e = 9 <= 10; let mut f = 11 >= 12; }").is_ok());
}

#[test]
fn test_binary_logical_operators() {
    assert!(analyze_code(
        "fn main() : void { let mut a = true && false; let mut b = true || false; }"
    )
    .is_ok());
}

#[test]
fn test_logical_operators_require_bool() {
    let result = analyze_code("fn main() : void { let x = 1 && 2; }");
    assert!(result.is_err());
}

// ============ EXPRESSION TESTS ============

#[test]
fn test_nested_arithmetic() {
    assert!(analyze_code("fn main() : void { let x = (1 + 2) * (3 - 4); }").is_ok());
}

#[test]
fn test_ternary_expression() {
    assert!(analyze_code("fn main() : void { let x = true ? 1 : 2; }").is_ok());
}

#[test]
fn test_ternary_condition_must_be_bool() {
    let result = analyze_code("fn main() : void { let x = 42 ? 1 : 2; }");
    assert!(result.is_err());
}

// ============ STRING CONCATENATION TESTS ============

#[test]
fn test_string_plus_string_concat() {
    assert!(analyze_code("fn main() : void { let mut s = \"hello\" + \"world\"; }").is_ok());
}

#[test]
fn test_string_plus_number_auto_cast() {
    // String + number should auto-cast to String
    assert!(analyze_code("fn main() : void { let mut s = \"number: \" + 42; }").is_ok());
}

#[test]
fn test_number_plus_string_auto_cast() {
    // number + String should auto-cast to String
    assert!(analyze_code("fn main() : void { let mut s = 42 + \" is the answer\"; }").is_ok());
}

#[test]
fn test_number_plus_number_addition() {
    assert!(analyze_code("fn main() : void { let mut n = 10 + 20; }").is_ok());
}

#[test]
fn test_float_plus_float_addition() {
    assert!(analyze_code("fn main() : void { let mut n = 1.5 + 2.5; }").is_ok());
}

// ============ BINARY OPERATOR TESTS ============

#[test]
fn test_bitwise_and_integers() {
    assert!(analyze_code("fn main() : void { let mut n = 5 & 3; }").is_ok());
}

#[test]
fn test_bitwise_or_integers() {
    assert!(analyze_code("fn main() : void { let mut n = 5 | 3; }").is_ok());
}

#[test]
fn test_bitwise_xor_integers() {
    assert!(analyze_code("fn main() : void { let mut n = 5 ^ 3; }").is_ok());
}

#[test]
fn test_shift_left() {
    assert!(analyze_code("fn main() : void { let mut n = 5 << 2; }").is_ok());
}

#[test]
fn test_shift_right() {
    assert!(analyze_code("fn main() : void { let mut n = 20 >> 2; }").is_ok());
}

#[test]
fn test_range_operator() {
    assert!(analyze_code("fn main() : void { for i of 0..10 { Console::println(i); } }").is_ok());
}

#[test]
fn test_range_inclusive_operator() {
    assert!(analyze_code("fn main() : void { for i of 0..=10 { Console::println(i); } }").is_ok());
}

// ============ COMPLEX EXPRESSION TESTS ============

#[test]
fn test_nested_function_calls() {
    assert!(analyze_code(
        "fn add(a : i32, b : i32) : i32 { return a + b; } \
             fn main() : void { let mut n = add(add(1, 2), add(3, 4)); }"
    )
    .is_ok());
}

#[test]
fn test_ternary_same_types() {
    assert!(analyze_code("fn main() : void { let mut n = true ? 10 : 20; }").is_ok());
}

#[test]
fn test_ternary_incompatible_types() {
    let result = analyze_code("fn main() : void { let x = true ? \"hello\" : 42; }");
    assert!(result.is_err());
}

#[test]
fn test_ternary_non_bool_condition() {
    let result = analyze_code("fn main() : void { let x = 42 ? 1 : 2; }");
    assert!(result.is_err());
}

#[test]
fn test_logical_and() {
    assert!(analyze_code("fn main() : void { let mut b = true && false; }").is_ok());
}

#[test]
fn test_logical_or() {
    assert!(analyze_code("fn main() : void { let mut b = true || false; }").is_ok());
}

#[test]
fn test_logical_not() {
    assert!(analyze_code("fn main() : void { let mut b = !true; }").is_ok());
}
