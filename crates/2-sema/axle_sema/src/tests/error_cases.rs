//! "Intentional error" programs — each test asserts `result.is_err()`
//! to confirm sema actively rejects the given shape.

use super::analyze_code;
use crate::error::ErrorCode;

// ============ INTENTIONAL ERROR TESTS (should fail at sema) ============

#[test]
fn test_error_string_subtraction() {
    // Cannot subtract strings
    let result = analyze_code(
        "fn main() : void { \
               let x = \"hello\" - \"world\"; \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_string_multiplication() {
    // Cannot multiply strings
    let result = analyze_code(
        "fn main() : void { \
               let x = \"hello\" * \"world\"; \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_string_division() {
    // Cannot divide strings
    let result = analyze_code(
        "fn main() : void { \
               let x = \"hello\" / \"world\"; \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_valid_string_concatenation() {
    // String + string SHOULD work
    let result = analyze_code(
        "fn main() : void { \
               let x = \"hello\" + \"world\"; \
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
    // Logical AND requires bool operands
    let result = analyze_code(
        "fn main() : void { \
               let x = 5 && 10; \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_logical_or_with_non_bool() {
    // Logical OR requires bool operands
    let result = analyze_code(
        "fn main() : void { \
               let x = \"hello\" || \"world\"; \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_if_condition_non_bool() {
    // If condition must be bool
    let result = analyze_code(
        "fn main() : void { \
               if (42) { Console::println(\"oops\"); } \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_while_condition_non_bool() {
    // While condition must be bool
    let result = analyze_code(
        "fn main() : void { \
               while (\"never\") { Console::println(\"loop\"); } \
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
               let x = true ? 42 : \"string\"; \
             }",
    );
    assert!(result.is_err());
}

#[test]
fn test_error_match_arm_type_mismatch() {
    // Match arms must have same type
    let result = analyze_code(
        "fn main() : void { \
               let x = match 1 { \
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
               let arr = [1, 2, \"three\"]; \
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
             pub fn add(x : i32, y : i32) : i32 { return x * y; } \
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
    let result = analyze_code("fn main() : void { Console::println(); }");
    assert!(result.is_ok());
}

#[test]
fn test_valid_variadic_builtin_multiple_args() {
    // print/println accept multiple arguments
    let result = analyze_code("fn main() : void { Console::println(1, 2, 3); }");
    assert!(result.is_ok());
}

#[test]
fn test_error_non_variadic_function_wrong_arity() {
    // User-defined functions with specific arity must match
    let result = analyze_code(
        "fn greet(name : string) : void { Console::println(name); } \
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

/// Importing an alias that clashes with an existing top-level global
/// must produce E0003. `register_import_binding` must check globals as
/// well as `functions_by_name` and `types_by_name`, otherwise global
/// collisions are silently shadowed.
///
/// The path is deliberately not `std`-rooted. A `std` path is resolved
/// against the library before the alias is bound (E0756), so the two
/// checks would race and this one would never be reached; every other root
/// binds first and collides here, which is the case under test.
#[test]
fn test_use_alias_clashes_with_global() {
    let result = analyze_code(
        "let foo : i32 = 0;
         use somewhere::foo;
         fn main() : void {}
",
    );
    let errs = result.expect_err("clash between global and use-alias must surface E0003");
    let conflict = errs.iter().any(|e| e.code == ErrorCode::E0003);
    assert!(
        conflict,
        "expected at least one E0003 (duplicate declaration); got {:#?}",
        errs
    );
}

/// Redeclaring a top-level global must surface E0003. `on_variable`
/// routes through `is_name_taken` before pushing the `HirGlobal`; without
/// the guard `insert_global` (a raw last-write-wins `HashMap::insert`)
/// would silently shadow the first, leaving an orphaned global on the
/// program and biasing name resolution to the last declaration.
#[test]
fn test_duplicate_global_emits_e0003() {
    let result = analyze_code("let foo : i32 = 0;\nlet foo : i32 = 1;\n");
    let errs = result.expect_err("a redeclared global must surface E0003");
    assert!(
        errs.iter().any(|e| e.code == ErrorCode::E0003),
        "expected at least one E0003 (duplicate declaration); got {:#?}",
        errs
    );
}

/// A global whose name collides with a function (cross-namespace) must
/// also surface E0003: `is_name_taken` consults every top-level map, so
/// `let foo = 0; fn foo() {}` can't slip through with each namespace
/// ignoring the other.
#[test]
fn test_global_vs_function_name_clash_emits_e0003() {
    let result = analyze_code("let foo : i32 = 0;\nfn foo() : void {}\n");
    let errs = result.expect_err("a global clashing with a function must surface E0003");
    assert!(
        errs.iter().any(|e| e.code == ErrorCode::E0003),
        "expected at least one E0003 (duplicate declaration); got {:#?}",
        errs
    );
}

/// An unknown type in a function signature must surface **once per
/// span**, not twice. Pass 2
/// (`preregister_signatures`) swallows its diagnostics via
/// `resolve_type_silent`; pass 3 (`lower_declarations`) stays the
/// canonical source.
#[test]
fn test_unknown_type_in_signature_emits_once() {
    let result = analyze_code("fn f(x : Inconnu) : Inconnu { return x; }");
    let errs = result.expect_err("two unknown types in signature must produce errors");
    let e0014_count = errs.iter().filter(|e| e.code == ErrorCode::E0014).count();
    assert_eq!(
        e0014_count, 2,
        "expected exactly 2 E0014 (one per Inconnu span), got {} — diagnostics: {:#?}",
        e0014_count, errs,
    );
}

/// `new shared <stdlib handle class>` is rejected with E0031: the
/// native ctor returns an `i64` registry handle, which a refcounted
/// `Shared<...>` header can't carry (the handle methods read back a
/// stale copy → cross-thread abort).
#[test]
fn test_new_shared_handle_class_rejected_e0031() {
    let result = analyze_code(
        "use std::concurrent::AtomicI32; \
         fn main() : void { let mut a = share new AtomicI32(0); }",
    );
    let errs = result.expect_err("share new on a handle class must be rejected");
    assert!(
        errs.iter().any(|e| e.code == ErrorCode::E0031),
        "expected E0031, got {:#?}",
        errs,
    );
}

/// `y /= 0` and `y %= 0` over an integer are refused with E0019 as `y / 0`
/// is, while the same compound over a float follows IEEE-754 and compiles.
#[test]
fn test_compound_division_by_literal_zero_over_integer_rejected_e0019() {
    for op in ["/=", "%="] {
        let source = format!("fn main() : void {{ let mut y : i32 = 8; y {op} 0; }}");
        let errs = analyze_code(&source).expect_err("an integer `y op= 0` must be rejected");
        assert!(
            errs.iter().any(|e| e.code == ErrorCode::E0019),
            "`y {op} 0`: expected E0019, got {errs:#?}",
        );
    }
    analyze_code("fn main() : void { let mut y : f64 = 8.0; y /= 0.0; y /= 0; }")
        .expect("a float compound division by zero is IEEE-754, not an error");
}
