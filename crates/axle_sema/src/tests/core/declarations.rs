//! Top-level + nested declarations + nested functions.
//!
//! Extracted from the legacy `tests/core.rs` (1294 L) — same
//! tests, organized thematically.

use super::super::analyze_code;

// ============ DECLARATION COLLECTION TESTS ============

#[test]
fn test_enum_duplicate_variant_errors() {
    // Regression for AUDIT_MAINTENANCE_AXLE_v2 § 13.1.13.
    let result = analyze_code("enum Color { Red, Red } fn main() : void { }");
    assert!(result.is_err());
}

#[test]
fn test_enum_distinct_variants_ok() {
    assert!(
        analyze_code("enum Color { Red, Green, Blue } fn main() : void { }").is_ok()
    );
}

#[test]
fn test_class_extends_tuple_errors() {
    // Regression for AUDIT_MAINTENANCE_AXLE_v2 § 13.1.14 — a non-named
    // base in `extends` position must produce a diagnostic instead of
    // being silently dropped.
    let result = analyze_code("class A extends (i32, i32) { } fn main() : void { }");
    assert!(result.is_err());
}

#[test]
fn test_multiple_function_declarations() {
    assert!(analyze_code(
        "fn foo() : i32 { return 1; } fn bar() : i32 { return 2; } fn main() : void { }"
    )
    .is_ok());
}

#[test]
fn test_forward_reference_to_function() {
    assert!(analyze_code(
        "fn main() : void { let x : auto = foo(); } fn foo() : i32 { return 42; }"
    )
    .is_ok());
}

#[test]
fn test_forward_reference_return_type_resolves() {
    // Regression: before `preregister_signatures` landed, a forward
    // reference picked up `HirType::Unit` as the callee's return
    // type, which the permissive `hir_assignable` masked for any
    // target type. The check is that a type mismatch between the
    // declared local type and the (forward-resolved) callee return
    // type is *detected* — here `string` return vs `i32` local.
    let result = analyze_code(
        "fn main() : void { let x : i32 = helper(); } \
             fn helper() : string { return \"hi\"; }",
    );
    assert!(
        result.is_err(),
        "forward-ref return type should be propagated, \
             letting `let x : i32 = helper()` fail when helper returns string"
    );
}

#[test]
fn test_struct_declaration() {
    assert!(analyze_code("struct User { name : string, age : i32 }").is_ok());
}

#[test]
fn test_class_declaration() {
    assert!(analyze_code("class Counter { value : i32 }").is_ok());
}

#[test]
fn test_interface_declaration() {
    assert!(analyze_code("interface Drawable { draw() : void; }").is_ok());
}

// ============ FUNCTION DECLARATION TESTS ============

#[test]
fn test_function_no_params() {
    assert!(analyze_code(
        "fn greet() : void { println(\"hello\"); } fn main() : void { greet(); }"
    )
    .is_ok());
}

#[test]
fn test_function_multiple_params() {
    assert!(analyze_code(
        "fn add(a : i32, b : i32, c : i32) : i32 { return a + b + c; } \
             fn main() : void { let n : auto = add(1, 2, 3); }"
    )
    .is_ok());
}

#[test]
fn test_function_return_type_mismatch() {
    let result = analyze_code(
            "fn getValue() : i32 { return \"not a number\"; } fn main() : void { let x : auto = getValue(); }",
        );
    assert!(result.is_err());
}

#[test]
fn test_function_param_type_check() {
    let result = analyze_code(
        "fn process(n : i32) : void { println(n); } \
             fn main() : void { process(\"string\"); }",
    );
    assert!(result.is_err());
}

#[test]
fn test_function_recursion() {
    assert!(analyze_code(
        "fn factorial(n : i32) : i32 { \
               if n <= 1 { return 1; } \
               return n * factorial(n - 1); \
             } \
             fn main() : void { let n : auto = factorial(5); }"
    )
    .is_ok());
}

// ============ NESTED DECLARATION TESTS ============

#[test]
fn test_nested_function_declaration() {
    assert!(analyze_code(
        "fn outer() : void { \
               fn inner() : void { println(\"inner\"); } \
               inner(); \
             }"
    )
    .is_ok());
}

#[test]
fn test_nested_struct_declaration() {
    assert!(analyze_code(
        "fn main() : void { \
               struct Point { x : i32, y : i32 } \
             }"
    )
    .is_ok());
}

#[test]
fn test_nested_scope_variable_shadowing() {
    assert!(analyze_code(
        "fn main() : void { \
               let x : i32 = 1; \
               { \
                 let x : i32 = 2; \
                 { \
                   let x : i32 = 3; \
                   println(x); \
                 } \
                 println(x); \
               } \
               println(x); \
             }"
    )
    .is_ok());
}

// ============ NESTED FUNCTION TESTS ============

#[test]
fn test_nested_function_declaration_compiles() {
    // Nested `fn` inside another `fn` body should lower without
    // error — previously treated as an unsupported stub.
    let src = "fn outer() : void { fn inner() : void { } }";
    assert!(analyze_code(src).is_ok(), "nested fn decl must compile");
}

#[test]
fn test_nested_function_call_resolves() {
    // Calling a nested function from the enclosing body must
    // resolve to `HirCallTarget::Function(fid)` — the pre-fix
    // behaviour registered it under `imports_by_name`, which
    // emitted a link-time external instead of an in-module call.
    let src = "fn outer() : void { fn helper() : void { } helper(); }";
    let result = analyze_code(src);
    assert!(
        result.is_ok(),
        "nested fn call must resolve: {:?}",
        result.err()
    );
    let hir = result.unwrap();
    // Both `outer` and `helper` should land on the program.
    let names: Vec<_> = hir.functions.iter().map(|f| f.name.as_str()).collect();
    assert!(names.contains(&"outer"), "outer missing: {:?}", names);
    assert!(names.contains(&"helper"), "helper missing: {:?}", names);
}

#[test]
fn test_nested_function_cannot_access_outer_locals() {
    // No closure captures yet — an outer local is not visible
    // from a nested fn body, must surface as an undefined-name
    // diagnostic.
    let src = "\
            fn outer() : void { \
                let x : i32 = 1; \
                fn inner() : i32 { return x; } \
            }";
    assert!(
        analyze_code(src).is_err(),
        "nested fn must not silently capture outer locals"
    );
}

#[test]
fn test_outer_locals_survive_nested_function() {
    // Lowering a nested fn snapshots + restores the parent's
    // scope; locals declared *before* the nested fn must still
    // resolve afterwards.
    let src = "\
            fn outer() : void { \
                let x : i32 = 1; \
                fn inner() : void { } \
                let y : i32 = x; \
            }";
    let result = analyze_code(src);
    assert!(
        result.is_ok(),
        "outer locals must survive nested fn: {:?}",
        result.err()
    );
}
