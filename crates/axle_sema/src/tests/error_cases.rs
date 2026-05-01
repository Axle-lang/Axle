//! "Intentional error" programs — each test asserts `result.is_err()`
//! to confirm sema actively rejects the given shape.

use super::analyze_code;

// ============ INTENTIONAL ERROR TESTS (should fail at sema) ============

#[test]
fn test_error_string_subtraction() {
    // Cannot subtract strings
    let result = analyze_code(
        "fn main() : void { \
               let x : auto = \"hello\" - \"world\"; \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_string_multiplication() {
    // Cannot multiply strings
    let result = analyze_code(
        "fn main() : void { \
               let x : auto = \"hello\" * \"world\"; \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_string_division() {
    // Cannot divide strings
    let result = analyze_code(
        "fn main() : void { \
               let x : auto = \"hello\" / \"world\"; \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_valid_string_concatenation() {
    // String + string SHOULD work
    let result = analyze_code(
        "fn main() : void { \
               let x : auto = \"hello\" + \"world\"; \
             }",
    );
    assert!(result.is_ok());
}

#[test]
fn test_error_undefined_variable_in_expression() {
    // Using undefined variable in expression should fail
    let result = analyze_code(
        "fn main() : void { \
               let x : i32 = undefined_var + 5; \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_undefined_function_call() {
    // Calling undefined function should fail
    let result = analyze_code(
        "fn main() : void { \
               undefined_function(); \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_wrong_parameter_count() {
    // Calling function with wrong number of params should fail
    let result = analyze_code(
        "fn add(a : i32, b : i32) : i32 { return a + b; } \
             fn main() : void { add(1); }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_wrong_parameter_type() {
    // Passing wrong type to function param should fail
    let result = analyze_code(
        "fn add(a : i32, b : i32) : i32 { return a + b; } \
             fn main() : void { add(\"string\", 5); }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_return_type_mismatch() {
    // Returning wrong type from function should fail
    let result = analyze_code(
        "fn get_number() : i32 { return \"not a number\"; } \
             fn main() : void { }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_missing_return_statement() {
    // Function with non-void return type and empty body should fail
    let result = analyze_code(
        "fn get_number() : i32 { } \
             fn main() : void { }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_logical_and_with_non_bool() {
    // Logical AND requires boolean operands
    let result = analyze_code(
        "fn main() : void { \
               let x : auto = 5 && 10; \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_logical_or_with_non_bool() {
    // Logical OR requires boolean operands
    let result = analyze_code(
        "fn main() : void { \
               let x : auto = \"hello\" || \"world\"; \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_if_condition_non_bool() {
    // If condition must be boolean
    let result = analyze_code(
        "fn main() : void { \
               if (42) { println(\"oops\"); } \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_while_condition_non_bool() {
    // While condition must be boolean
    let result = analyze_code(
        "fn main() : void { \
               while (\"never\") { println(\"loop\"); } \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_const_reassignment() {
    // Cannot reassign const (constant)
    let result = analyze_code(
        "fn main() : void { \
               const x : i32 = 5; \
               x = 10; \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_ternary_branch_type_mismatch() {
    // Ternary branches must have same type
    let result = analyze_code(
        "fn main() : void { \
               let x : auto = true ? 42 : \"string\"; \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_match_arm_type_mismatch() {
    // Match arms must have same type
    let result = analyze_code(
        "fn main() : void { \
               let x : auto = match 1 { \
                 1 => 42, \
                 _ => \"string\" \
               }; \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_array_mixed_types() {
    // Array literals should have consistent types
    let result = analyze_code(
        "fn main() : void { \
               let arr : auto = [1, 2, \"three\"]; \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_duplicate_variable_declaration() {
    // Cannot declare same variable twice in same scope
    let result = analyze_code(
        "fn main() : void { \
               let x : i32 = 5; \
               let x : i32 = 10; \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_duplicate_function_definition() {
    // Cannot define same function twice
    let result = analyze_code(
        "fn add(a : i32, b : i32) : i32 { return a + b; } \
             fn add(x : i32, y : i32) : i32 { return x * y; } \
             fn main() : void { }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_builtin_wrong_arity() {
    // Builtin exit requires exactly 1 argument
    let result = analyze_code("fn main() : void { exit(0, 1); }");
    assert!(result.is_err());
}

#[test]
fn test_error_builtin_wrong_type() {
    // Builtin exit expects i32, not string
    let result = analyze_code("fn main() : void { exit(\"zero\"); }");
    assert!(result.is_err());
}

#[test]
fn test_valid_variadic_builtin_zero_args() {
    // print/println accept zero or more arguments
    let result = analyze_code("fn main() : void { println(); }");
    assert!(result.is_ok());
}

#[test]
fn test_valid_variadic_builtin_multiple_args() {
    // print/println accept multiple arguments
    let result = analyze_code("fn main() : void { println(1, 2, 3); }");
    assert!(result.is_ok());
}

#[test]
fn test_error_non_variadic_function_wrong_arity() {
    // User-defined functions with specific arity must match
    let result = analyze_code(
        "fn greet(name : string) : void { println(name); } \
             fn main() : void { greet(\"Alice\", \"Bob\"); }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_array_index_non_integer() {
    // Array index must be integer
    let result = analyze_code(
        "fn main() : void { \
               let arr : [i32] = [1, 2, 3]; \
               let x : i32 = arr[\"zero\"]; \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_cannot_call_non_function() {
    // Trying to call a non-function variable should fail
    let result = analyze_code(
        "fn main() : void { \
               let x : i32 = 42; \
               x(); \
             }",
    );
    assert!(result.is_err());
}

/// Audit S-10 / D-02: importing an alias that clashes with an
/// existing top-level global must produce E0003. Pre-fix,
/// `register_import_binding` only checked `functions_by_name` and
/// `types_by_name`, leaving global collisions silently shadowed.
#[test]
fn test_use_alias_clashes_with_global() {
    use crate::error::ErrorCode;
    let result = analyze_code(
        "let foo : i32 = 0;\n\
         use std::io::foo;\n\
         fn main() : void {}\n",
    );
    let errs = result.expect_err("clash between global and use-alias must surface E0003");
    let conflict = errs.iter().any(|e| e.code == ErrorCode::E0003);
    assert!(
        conflict,
        "expected at least one E0003 (duplicate declaration); got {:#?}",
        errs
    );
}

/// Audit S-02 / D-01: an unknown type in a function signature must
/// surface **once per span**, not twice. Pre-fix, both pass 2
/// (`preregister_signatures`) and pass 3 (`lower_declarations`)
/// resolved the same `AxleType::Named { "Inconnu", ... }` and each
/// pushed an `E0014` for it — the user saw four diagnostics for two
/// occurrences. Post-fix, pass 2 swallows its diagnostics via
/// `resolve_type_silent`; pass 3 stays the canonical source.
#[test]
fn test_unknown_type_in_signature_emits_once() {
    use crate::error::ErrorCode;
    let result = analyze_code("fn f(x : Inconnu) : Inconnu { return x; }");
    let errs = result.expect_err("two unknown types in signature must produce errors");
    let e0014_count = errs.iter().filter(|e| e.code == ErrorCode::E0014).count();
    assert_eq!(
        e0014_count, 2,
        "expected exactly 2 E0014 (one per Inconnu span), got {} — diagnostics: {:#?}",
        e0014_count, errs,
    );
}
