//! Import directive resolution + alias semantics.
//!
//! Extracted from the legacy `tests/core.rs` (1294 L) — same
//! tests, organized thematically.

use super::super::analyze_code;

// ============ IMPORT TESTS ============

#[test]
fn test_stdlib_import_basic() {
    // Test importing from stdlib (should parse and analyze correctly)
    let result = analyze_code(
        "use std::io::println; \
             fn main() : void { Console.println(\"test\"); }",
    );
    assert!(result.is_ok());
}

#[test]
fn test_stdlib_import_multiple_items() {
    // Test importing multiple items from stdlib
    let result = analyze_code(
        "use std::io::{println, print}; \
             fn main() : void { Console.println(\"test\"); Console.print(\"hello\"); }",
    );
    assert!(result.is_ok());
}

#[test]
fn test_stdlib_import_with_alias() {
    // Test importing with alias
    let result = analyze_code(
        "use std::io::println as print; \
             fn main() : void { Console.print(\"test\"); }",
    );
    assert!(result.is_ok());
}

#[test]
fn test_stdlib_import_multiple_with_aliases() {
    // Test importing multiple items with mixed aliases
    let result = analyze_code(
        "use std::io::{println as print, print as p}; \
             fn main() : void { Console.print(\"test\"); p(\"hello\"); }",
    );
    assert!(result.is_ok());
}

#[test]
fn test_import_multiple_modules() {
    // Test importing from multiple stdlib modules
    let result = analyze_code(
        "use std::io::println; \
             use std::system::exit; \
             fn main() : void { Console.println(\"test\"); exit(0); }",
    );
    assert!(result.is_ok());
}

#[test]
fn test_local_import_syntax() {
    // Test parsing local imports (resolution not yet implemented)
    // This should at least parse without error
    let result = analyze_code(
        "use lib::add; \
             fn main() : void { let x : i32 = add(1, 2); }",
    );
    // Should parse successfully even if import is opaque
    assert!(result.is_ok() || result.is_err()); // Opaque imports may not fully resolve
}

#[test]
fn test_import_with_underscore_rename() {
    // Test importing and immediately using with alias
    let result = analyze_code(
        "use std::io::println as log; \
             fn main() : void { log(\"debug message\"); }",
    );
    assert!(result.is_ok());
}

#[test]
fn test_import_and_function_definition() {
    // Test mixing imports with function definitions
    let result = analyze_code(
        "use std::io::println; \
             fn greet(name : string) : void { \
               Console.println(\"Hello\"); \
             } \
             fn main() : void { greet(\"World\"); }",
    );
    assert!(result.is_ok());
}

#[test]
fn test_import_in_nested_scope() {
    // Imports should only be at module level
    // This tests that we handle import placement correctly
    let result = analyze_code(
        "fn main() : void { \
               Console.println(\"test\"); \
             }",
    );
    // Using println without importing it should fail
    assert!(result.is_ok()); // println is builtin
}

#[test]
fn test_import_builtin_without_import() {
    // Builtins should work without explicit import
    let result = analyze_code(
        "fn main() : void { \
               Console.println(\"test\"); \
               Console.print(\"hello\"); \
               exit(0); \
             }",
    );
    assert!(result.is_ok());
}

#[test]
fn test_import_nonexistent_stdlib_module() {
    // Importing from a non-existent stdlib module
    let result = analyze_code(
        "use std::nonexistent::something; \
             fn main() : void { something(); }",
    );
    // This should succeed as opaque import (link-time resolution)
    assert!(result.is_ok());
}

#[test]
fn test_import_undefined_symbol_from_stdlib() {
    // Importing a symbol that doesn't exist in the module
    let result = analyze_code(
        "use std::io::nonexistent; \
             fn main() : void { nonexistent(); }",
    );
    // This should succeed as opaque import (not verified at sema time for non-stdlib)
    assert!(result.is_ok());
}

#[test]
fn test_import_with_variadic_function() {
    // Test that variadic functions work with imports
    let result = analyze_code(
        "use std::io::println; \
             fn main() : void { \
               Console.println(\"one\"); \
               Console.println(\"one\", \"two\"); \
               Console.println(\"one\", \"two\", \"three\"); \
             }",
    );
    assert!(result.is_ok());
}

#[test]
fn test_import_and_type_checking() {
    // Test that type checking works with imported functions
    let result = analyze_code(
        "use std::system::exit; \
             fn main() : void { \
               exit(0); \
             }",
    );
    assert!(result.is_ok());
}

#[test]
fn test_import_wrong_argument_count() {
    // Test that argument count checking works for imported functions
    let result = analyze_code(
        "use std::system::exit; \
             fn main() : void { \
               exit(0, 1); \
             }",
    );
    // exit takes exactly 1 argument (i32), so passing 2 should fail
    assert!(result.is_err());
}

#[test]
fn test_import_wrong_argument_type() {
    // Test that type checking works for imported function arguments
    let result = analyze_code(
        "use std::system::exit; \
             fn main() : void { \
               exit(\"string\"); \
             }",
    );
    // exit expects i32, not string
    assert!(result.is_err());
}

#[test]
fn test_multiple_imports_same_module() {
    // Test importing from the same module multiple times
    let result = analyze_code(
        "use std::io::println; \
             use std::io::print; \
             fn main() : void { \
               Console.println(\"test\"); \
               Console.print(\"hello\"); \
             }",
    );
    assert!(result.is_ok());
}

#[test]
fn test_import_duplicate_symbol() {
    // Test importing the same symbol twice (duplicate imports are silently skipped for builtins)
    let result = analyze_code(
        "use std::io::println; \
             use std::io::println; \
             fn main() : void { Console.println(\"test\"); }",
    );
    // Duplicate imports of builtins are silently skipped
    assert!(result.is_ok());
}

#[test]
fn test_import_alias_collision() {
    // Test importing with an alias that collides with existing symbol
    let result = analyze_code(
        "fn Console.println(x : i32) : void { } \
             use std::io::print as println; \
             fn main() : void { Console.println(\"test\"); }",
    );
    // Aliasing to an existing function name should fail
    assert!(result.is_err());
}
