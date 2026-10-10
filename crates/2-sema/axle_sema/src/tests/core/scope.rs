//! Scope, shadowing, mutability, globals, variables.

use crate::tests::analyze_code;

// ============ SCOPE AND SHADOWING TESTS ============

#[test]
fn test_variable_scope_basic() {
    assert!(analyze_code("fn main() : void { { let x = 1; } }").is_ok());
}

#[test]
fn test_variable_shadowing_allowed() {
    assert!(analyze_code("fn main() : void { let x = 1; { let x = 2; } }").is_ok());
}

#[test]
fn test_duplicate_variable_same_scope() {
    let result = analyze_code("fn main() : void { let x = 1; let x = 2; }");
    assert!(result.is_err());
}

// ============ MUTABILITY TESTS ============

#[test]
fn test_mutable_variable_modification() {
    assert!(analyze_code("fn main() : void { let mut x = 42; x = 100; }").is_ok());
}

#[test]
fn test_immutable_variable_modification() {
    // A `let` binding is immutable: the write is E0004, the same refusal the
    // `const` spelling used to raise.
    let result = analyze_code("fn main() : void { let x = 42; x = 100; }");
    assert!(result.is_err());
}

// ============ GLOBAL SCOPE TESTS ============

#[test]
fn test_global_variable() {
    assert!(
        analyze_code("let global_x : i32 = 10; fn main() : void { let local = global_x; }").is_ok()
    );
}

#[test]
fn test_undefined_global_variable() {
    let result = analyze_code("fn main() : void { let x = undefined_global; }");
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
        "struct Point { x : i32, y : i32 } fn main() : void { let mut p : Point = new Point(); }",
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
                 Console::println(x); \
               } \
               Console::println(x); \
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
               Console::println(x); \
             }"
    )
    .is_ok());
}

#[test]
fn test_immutable_variable_cannot_reassign() {
    // A `let` binding is immutable; `let mut` is the spelling a body writes.
    let result = analyze_code("fn main() : void { let x : i32 = 5; x = 10; }");
    assert!(result.is_err());
}

#[test]
fn test_multiple_declarations_same_scope() {
    assert!(analyze_code(
        "fn main() : void { \
               let x : i32 = 1; \
               let y : i32 = 2; \
               let z : i32 = 3; \
               Console::println(x); Console::println(y); Console::println(z); \
             }"
    )
    .is_ok());
}
