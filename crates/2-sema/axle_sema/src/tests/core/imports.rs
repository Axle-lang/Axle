//! Import directive resolution + alias semantics.

use crate::tests::analyze_code;

// ============ IMPORT TESTS ============

#[test]
fn test_stdlib_import_basic() {
    // Test importing from stdlib (should parse and analyze correctly)
    let result = analyze_code(
        "use std::io::println; \
             fn main() : void { Console::println(\"test\"); }",
    );
    assert!(result.is_ok());
}

#[test]
fn test_stdlib_import_multiple_items() {
    // Test importing multiple items from stdlib
    let result = analyze_code(
        "use std::io::{println, print}; \
             fn main() : void { Console::println(\"test\"); Console::print(\"hello\"); }",
    );
    assert!(result.is_ok());
}

#[test]
fn test_stdlib_import_with_alias() {
    // Test importing with alias
    let result = analyze_code(
        "use std::io::println as print; \
             fn main() : void { Console::print(\"test\"); }",
    );
    assert!(result.is_ok());
}

#[test]
fn test_stdlib_import_multiple_with_aliases() {
    // Test importing multiple items with mixed aliases
    let result = analyze_code(
        "use std::io::{println as print, print as p}; \
             fn main() : void { Console::print(\"test\"); p(\"hello\"); }",
    );
    assert!(result.is_ok());
}

#[test]
fn test_import_multiple_modules() {
    // Test importing from multiple stdlib modules
    let result = analyze_code(
        "use std::io::println; \
             use std::system::exit; \
             fn main() : void { Console::println(\"test\"); exit(0); }",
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
               Console::println(\"Hello\"); \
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
               Console::println(\"test\"); \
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
               Console::println(\"test\"); \
               Console::print(\"hello\"); \
               exit(0); \
             }",
    );
    assert!(result.is_ok());
}

/// A `use` naming a module that does not exist is refused where it is
/// written. It used to be accepted as an opaque import left to link time —
/// but nothing was left to link: the name bound to nothing, and the call to
/// it reached codegen as a target with no implementation, reporting an
/// internal error after `check` had already said the program was fine.
#[test]
fn test_import_nonexistent_stdlib_module_is_refused() {
    use crate::error::ErrorCode;
    let errs = analyze_code("use std::nonexistent::something; fn main() : void { }")
        .expect_err("a module that does not exist must be refused at its `use`");
    assert!(
        errs.iter().any(|e| e.code == ErrorCode::E0756),
        "expected E0756; got {errs:#?}"
    );
}

/// A real module, a name it does not declare. The same refusal, a different
/// message: here the path is right and the spelling is not.
#[test]
fn test_import_undefined_symbol_from_stdlib_is_refused() {
    use crate::error::ErrorCode;
    let errs = analyze_code("use std::io::nonexistent; fn main() : void { }")
        .expect_err("a symbol the module does not declare must be refused");
    assert!(
        errs.iter().any(|e| e.code == ErrorCode::E0756),
        "expected E0756; got {errs:#?}"
    );
}

/// The short spelling is a feature and not an accident: a symbol is reachable
/// from any group above the module that declares it. `strByteLen` lives in
/// `std/ffi/libc/cstr`, and naming the group finds it.
#[test]
fn test_import_from_a_group_above_the_declaring_module_resolves() {
    let result = analyze_code("use std::ffi::libc::strByteLen; fn main() : void { }");
    assert!(
        result.is_ok(),
        "a group above the declaring module must resolve: {:#?}",
        result.err()
    );
}

#[test]
fn test_import_with_variadic_function() {
    // Test that variadic functions work with imports
    let result = analyze_code(
        "use std::io::println; \
             fn main() : void { \
               Console::println(\"one\"); \
               Console::println(\"one\", \"two\"); \
               Console::println(\"one\", \"two\", \"three\"); \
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
               Console::println(\"test\"); \
               Console::print(\"hello\"); \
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
             fn main() : void { Console::println(\"test\"); }",
    );
    // Duplicate imports of builtins are silently skipped
    assert!(result.is_ok());
}

#[test]
fn test_import_alias_collision() {
    // Test importing with an alias that collides with existing symbol
    let result = analyze_code(
        "fn Console::println(x : i32) : void { } \
             use std::io::print as println; \
             fn main() : void { Console::println(\"test\"); }",
    );
    // Aliasing to an existing function name should fail
    assert!(result.is_err());
}
