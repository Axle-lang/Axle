//! Scope, shadowing, mutability, globals, variables.
//!
//! Extracted from the legacy `tests/core.rs` (1294 L) — same
//! tests, organized thematically.

use super::super::analyze_code;

// ============ SCOPE AND SHADOWING TESTS ============

#[test]
fn test_variable_scope_basic() {
    assert!(analyze_code("fn main() : void { { let x : auto = 1; } }").is_ok());
}

#[test]
fn test_variable_shadowing_allowed() {
    assert!(analyze_code("fn main() : void { let x : auto = 1; { let x : auto = 2; } }").is_ok());
}

#[test]
fn test_duplicate_variable_same_scope() {
    let result = analyze_code("fn main() : void { let x : auto = 1; let x : auto = 2; }");
    assert!(result.is_err());
}

// ============ MUTABILITY TESTS ============

#[test]
fn test_mutable_variable_modification() {
    assert!(analyze_code("fn main() : void { let x : auto = 42; x = 100; }").is_ok());
}

#[test]
fn test_immutable_variable_modification() {
    let result = analyze_code("fn main() : void { const x : auto = 42; x = 100; }");
    assert!(result.is_err());
}

// ============ GLOBAL SCOPE TESTS ============

#[test]
fn test_global_variable() {
    assert!(analyze_code(
        "let global_x : i32 = 10; fn main() : void { let local : auto = global_x; }"
    )
    .is_ok());
}

#[test]
fn test_undefined_global_variable() {
    let result = analyze_code("fn main() : void { let x : auto = undefined_global; }");
    assert!(result.is_err());
}

#[test]
fn test_undefined_type_in_variable_declaration() {
    let result = analyze_code("fn main() : void { let x : int = 42; }");
    assert!(result.is_err());
}

#[test]
fn test_undefined_type_in_function_parameter() {
    let result = analyze_code("fn add(a : int, b : i32) : i32 { return a + b; }");
    assert!(result.is_err());
}

#[test]
fn test_undefined_type_in_function_return() {
    let result = analyze_code("fn getValue() : int { return 42; }");
    assert!(result.is_err());
}

#[test]
fn test_user_defined_struct_type_is_valid() {
    let result = analyze_code(
        "struct Point { x : i32, y : i32 } fn main() : void { let p : Point = new Point(); }",
    );
    assert!(result.is_ok());
}

// ============ SCOPE AND VARIABLE TESTS ============

#[test]
fn test_variable_shadowing() {
    assert!(analyze_code(
        "fn main() : void { \
               let x : i32 = 5; \
               { \
                 let x : i32 = 10; \
                 Console.println(x); \
               } \
               Console.println(x); \
             }"
    )
    .is_ok());
}

#[test]
fn test_mutable_variable_assignment() {
    assert!(analyze_code(
        "fn main() : void { \
               let mut x : i32 = 5; \
               x = 10; \
               Console.println(x); \
             }"
    )
    .is_ok());
}

#[test]
fn test_immutable_variable_cannot_reassign() {
    // `const` variables are immutable; `let` variables are mutable by default
    let result = analyze_code("fn main() : void { const x : i32 = 5; x = 10; }");
    assert!(result.is_err());
}

#[test]
fn test_multiple_declarations_same_scope() {
    assert!(analyze_code(
        "fn main() : void { \
               let x : i32 = 1; \
               let y : i32 = 2; \
               let z : i32 = 3; \
               Console.println(x); Console.println(y); Console.println(z); \
             }"
    )
    .is_ok());
}
