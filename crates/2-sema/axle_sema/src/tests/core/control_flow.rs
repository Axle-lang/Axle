//! Function calls, returns, control flow, variadic, arrays.

use crate::tests::analyze_code;

// ============ FUNCTION CALL TESTS ============

#[test]
fn test_function_call_existing() {
    assert!(
        analyze_code("fn foo() : i32 { return 42; } fn main() : void { let x = foo(); }").is_ok()
    );
}

#[test]
fn test_function_call_undefined() {
    let result = analyze_code("fn main() : void { let x = undefined_func(); }");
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
    assert!(analyze_code("fn main() : void { for i of 0..10 { break; } }").is_ok());
}

#[test]
fn test_break_outside_loop() {
    let result = analyze_code("fn main() : void { break; }");
    assert!(result.is_err());
}

#[test]
fn test_continue_in_loop() {
    assert!(analyze_code("fn main() : void { for i of 0..10 { continue; } }").is_ok());
}

#[test]
fn test_continue_outside_loop() {
    let result = analyze_code("fn main() : void { continue; }");
    assert!(result.is_err());
}

// ============ NON-VARIADIC ARITY TESTS ============
//
// All output goes through `Console::print` / `Console::println`; the
// variadic-arity sema check lives on the underlying `BuiltinId`, exercised by
// integration tests that run with the real stdlib metadata loaded.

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
    assert!(analyze_code("fn main() : void { let arr = [1, 2, 3]; }").is_ok());
}

#[test]
fn test_array_literal_strings() {
    assert!(analyze_code("fn main() : void { let arr = [\"a\", \"b\", \"c\"]; }").is_ok());
}

#[test]
fn test_array_mixed_types_fails() {
    let result = analyze_code("fn main() : void { let arr = [1, \"two\", 3]; }");
    assert!(result.is_err());
}

/// `for x of arr` over an array lowers: sema desugars it to the counted loop
/// `for ($for_index of 0..arr.length) { let x = arr[$for_index]; … }`, so it
/// never reaches the `Range`-only check.
#[test]
fn test_array_for_loop_desugars_to_a_counted_loop() {
    let result = analyze_code(
        "fn main() : void { let arr = [1, 2, 3]; for x of arr { Console::println(x); } }",
    );
    assert!(
        result.is_ok(),
        "for-of over an array must lower; got {:?}",
        result
    );
}

/// The array desugar is gated on the type *saying* array. A class handle types
/// as a pointer to its class — the same shape a heap buffer of that class has —
/// so a class that declares no iteration protocol keeps its E0517, rather than
/// being walked as if it were a run of elements.
#[test]
fn test_class_handle_without_an_iteration_protocol_for_loop_is_rejected() {
    let result = analyze_code(
        "class Bag { n : i32; constructor() { self.n = 0; } } \
         fn main() : void { let mut b = new shared Bag(); for x of b { } }",
    );
    assert!(
        result.is_err(),
        "for-of over a class handle must be rejected by sema; got {:?}",
        result
    );
}

// ============ CONTROL FLOW TESTS ============

#[test]
fn test_if_without_else() {
    assert!(analyze_code("fn main() : void { if true { Console::println(\"yes\"); } }").is_ok());
}

#[test]
fn test_if_else_both_blocks() {
    assert!(analyze_code(
        "fn main() : void { if true { Console::println(\"yes\"); } else { Console::println(\"no\"); } }"
    )
    .is_ok());
}

#[test]
fn test_if_condition_non_bool() {
    let result = analyze_code("fn main() : void { if 42 { Console::println(\"yes\"); } }");
    assert!(result.is_err());
}

#[test]
fn test_while_loop() {
    assert!(
        analyze_code("fn main() : void { let mut i : i32 = 0; while i < 10 { i = i + 1; } }")
            .is_ok()
    );
}

#[test]
fn test_do_while_loop() {
    assert!(analyze_code(
        "fn main() : void { let mut i : i32 = 0; do { i = i + 1; } while i < 10; }"
    )
    .is_ok());
}

#[test]
fn test_for_loop_with_condition() {
    // Classic C-style for loop with declared loop variable
    assert!(analyze_code(
        "fn main() : void { let mut i : i32 = 0; for ; i < 10; i = i + 1 { Console::println(i); } }"
    )
    .is_ok());
}

#[test]
fn test_match_same_types() {
    assert!(analyze_code(
        "fn main() : void { \
               match 1 { \
                 1 => { Console::println(\"one\"); } \
                 2 => { Console::println(\"two\"); } \
                 _ => { Console::println(\"other\"); } \
               } \
             }"
    )
    .is_ok());
}

#[test]
fn test_match_bool_const_patterns_is_exhaustive() {
    // Two file-scope `const bool`s named as patterns cover both `true` and
    // `false`, so the match is exhaustive. A *local* of the same name would be
    // the arm's own binding instead: the comparison is for a name the arm does
    // not bind, and a local is one it does.
    let src = "const YES : bool = true; \
               const NO : bool = false; \
               fn choose(b : bool) : i32 { \
                   match b { \
                     YES => { return 1; } \
                     NO => { return 0; } \
                   } \
                   return -1; \
               }";
    assert!(
        analyze_code(src).is_ok(),
        "const-bool match should be exhaustive: {:?}",
        analyze_code(src).err()
    );
}

#[test]
fn test_match_bool_single_const_pattern_not_exhaustive() {
    // Only `true` is covered by the single `const` arm, so the match stays
    // non-exhaustive — the const-value fix must not over-approve coverage.
    let src = "fn choose(b : bool) : i32 { \
                   const YES : bool = true; \
                   match b { YES => { return 1; } } \
                   return -1; \
               }";
    assert!(
        analyze_code(src).is_err(),
        "single-const bool match must stay non-exhaustive"
    );
}
