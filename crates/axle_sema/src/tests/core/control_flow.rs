//! Function calls, returns, control flow, variadic, arrays.
//!
//! Extracted from the legacy `tests/core.rs` (1294 L) — same
//! tests, organized thematically.

use super::super::analyze_code;

// ============ FUNCTION CALL TESTS ============

#[test]
fn test_function_call_existing() {
    assert!(analyze_code(
        "fn foo() : i32 { return 42; } fn main() : void { let x : auto = foo(); }"
    )
    .is_ok());
}

#[test]
fn test_function_call_undefined() {
    let result = analyze_code("fn main() : void { let x : auto = undefined_func(); }");
    assert!(result.is_err());
}

// ============ RETURN TYPE TESTS ============

#[test]
fn test_return_type_matches() {
    assert!(analyze_code("fn getValue() : i32 { return 42; }").is_ok());
}

#[test]
fn test_return_type_mismatch() {
    let result = analyze_code("fn getValue() : i32 { return \"hello\"; }");
    assert!(result.is_err());
}

#[test]
fn test_return_void_explicit() {
    assert!(analyze_code("fn main() : void { return; }").is_ok());
}

// ============ CONTROL FLOW TESTS ============

#[test]
fn test_break_in_loop() {
    assert!(analyze_code("fn main() : void { for i in 0..10 { break; } }").is_ok());
}

#[test]
fn test_break_outside_loop() {
    let result = analyze_code("fn main() : void { break; }");
    assert!(result.is_err());
}

#[test]
fn test_continue_in_loop() {
    assert!(analyze_code("fn main() : void { for i in 0..10 { continue; } }").is_ok());
}

#[test]
fn test_continue_outside_loop() {
    let result = analyze_code("fn main() : void { continue; }");
    assert!(result.is_err());
}

#[test]
fn test_break_in_switch_ok() {
    // `break` inside a `switch` arm targets the switch, not an enclosing
    // loop — it's valid even with no surrounding loop.
    assert!(
        analyze_code("fn main() : void { switch (1) { case 1: { break; } default: { } } }")
            .is_ok()
    );
}

#[test]
fn test_continue_in_switch_without_loop_errors() {
    // Regression for AUDIT_MAINTENANCE_AXLE_v2 § 13.1.10 — `continue`
    // inside a `switch` arm with no surrounding loop must raise E0013.
    let result =
        analyze_code("fn main() : void { switch (1) { case 1: { continue; } default: { } } }");
    assert!(result.is_err());
}

// ============ VARIADIC FUNCTION TESTS ============

#[test]
fn test_variadic_print_one_arg() {
    assert!(analyze_code("fn main() : void { print(\"hello\"); }").is_ok());
}

#[test]
fn test_variadic_print_multiple_args() {
    assert!(analyze_code("fn main() : void { print(\"hello\", 42, 3.14); }").is_ok());
}

#[test]
fn test_variadic_println_no_args() {
    assert!(analyze_code("fn main() : void { println(); }").is_ok());
}

#[test]
fn test_variadic_println_many_args() {
    assert!(analyze_code("fn main() : void { println(1, 2, 3, 4, 5, \"test\"); }").is_ok());
}

#[test]
fn test_non_variadic_exit_requires_exact_args() {
    // exit() takes exactly one i32 argument
    let result = analyze_code("fn main() : void { exit(0, 1); }");
    assert!(result.is_err());
}

#[test]
fn test_non_variadic_exit_single_arg() {
    assert!(analyze_code("fn main() : void { exit(0); }").is_ok());
}

// ============ ARRAY TESTS ============

#[test]
fn test_array_literal_integers() {
    assert!(analyze_code("fn main() : void { let arr : auto = [1, 2, 3]; }").is_ok());
}

#[test]
fn test_array_literal_strings() {
    assert!(analyze_code("fn main() : void { let arr : auto = [\"a\", \"b\", \"c\"]; }").is_ok());
}

#[test]
fn test_array_mixed_types_fails() {
    let result = analyze_code("fn main() : void { let arr : auto = [1, \"two\", 3]; }");
    assert!(result.is_err());
}

/// Audit Wave 1.3: iterator-protocol lowering over arrays /
/// collections is pending; sema rejects `for x in arr` so users
/// see a real diagnostic instead of a silently-degenerate codegen
/// pass. Once Wave 5 ships an `Iterable<T>` protocol, this test
/// flips back to `is_ok()` and gains a runtime smoke check.
#[test]
fn test_array_for_loop_rejected_until_iterator_protocol() {
    let result = analyze_code(
        "fn main() : void { let arr : auto = [1, 2, 3]; for x in arr { println(x); } }",
    );
    assert!(
        result.is_err(),
        "for-of over an array must currently be rejected by sema; got {:?}",
        result
    );
}

// ============ CONTROL FLOW TESTS ============

#[test]
fn test_if_without_else() {
    assert!(analyze_code("fn main() : void { if true { println(\"yes\"); } }").is_ok());
}

#[test]
fn test_if_else_both_blocks() {
    assert!(analyze_code(
        "fn main() : void { if true { println(\"yes\"); } else { println(\"no\"); } }"
    )
    .is_ok());
}

#[test]
fn test_if_condition_non_bool() {
    let result = analyze_code("fn main() : void { if 42 { println(\"yes\"); } }");
    assert!(result.is_err());
}

#[test]
fn test_while_loop() {
    assert!(
        analyze_code("fn main() : void { let i : i32 = 0; while i < 10 { i = i + 1; } }").is_ok()
    );
}

#[test]
fn test_do_while_loop() {
    assert!(
        analyze_code("fn main() : void { let i : i32 = 0; do { i = i + 1; } while i < 10; }")
            .is_ok()
    );
}

#[test]
fn test_for_loop_with_condition() {
    // Classic C-style for loop with declared loop variable
    assert!(analyze_code(
        "fn main() : void { let i : i32 = 0; for ; i < 10; i = i + 1 { println(i); } }"
    )
    .is_ok());
}

#[test]
fn test_match_same_types() {
    assert!(analyze_code(
        "fn main() : void { \
               match 1 { \
                 1 => { println(\"one\"); } \
                 2 => { println(\"two\"); } \
                 _ => { println(\"other\"); } \
               } \
             }"
    )
    .is_ok());
}
