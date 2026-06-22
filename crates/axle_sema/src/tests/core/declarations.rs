//! Top-level + nested declarations + nested functions.

use crate::tests::analyze_code;

// ============ DECLARATION COLLECTION TESTS ============

#[test]
fn test_enum_duplicate_variant_errors() {
    let result = analyze_code("enum Color { Red, Red } fn main() : void { }");
    assert!(result.is_err());
}

#[test]
fn test_enum_distinct_variants_ok() {
    assert!(analyze_code("enum Color { Red, Green, Blue } fn main() : void { }").is_ok());
}

#[test]
fn test_class_extends_tuple_errors() {
    // A non-named base in `extends` position must produce a diagnostic
    // instead of being silently dropped.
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
    assert!(
        analyze_code("fn main() : void { let x = foo(); } fn foo() : i32 { return 42; }").is_ok()
    );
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

/// An interface-typed receiver resolves a contract method against the
/// interface's `methods` list (RTTI-backed dispatch), so `r.read()` on
/// `r : Reader` typechecks even though no class method table is consulted.
#[test]
fn test_interface_typed_receiver_resolves_contract_method() {
    let src = "interface Reader { read() : i32; } \
               class Mem implements Reader { \
                   v : i32, \
                   constructor(v : i32) { this.v = v; } \
                   fn read() : i32 { return this.v; } \
               } \
               fn use_reader(r : Reader) : i32 { return r.read(); } \
               fn main() : void { let m : Mem = new Mem(1); let _ = use_reader(m); }";
    assert!(
        analyze_code(src).is_ok(),
        "a contract method on an interface-typed receiver must resolve"
    );
}

/// A method absent from the interface contract is rejected — the
/// interface path does not fall back to `method_not_found` on a class
/// table it never had (E0030).
#[test]
fn test_interface_typed_receiver_unknown_method_rejected() {
    let src = "interface Reader { read() : i32; } \
               class Mem implements Reader { \
                   v : i32, \
                   constructor(v : i32) { this.v = v; } \
                   fn read() : i32 { return this.v; } \
               } \
               fn use_reader(r : Reader) : i32 { return r.write(); } \
               fn main() : void { let m : Mem = new Mem(1); let _ = use_reader(m); }";
    assert!(
        analyze_code(src).is_err(),
        "a method not in the interface contract must be rejected"
    );
}

// ============ FUNCTION DECLARATION TESTS ============

#[test]
fn test_function_no_params() {
    assert!(analyze_code(
        "fn greet() : void { Console::println(\"hello\"); } fn main() : void { greet(); }"
    )
    .is_ok());
}

#[test]
fn test_function_multiple_params() {
    assert!(analyze_code(
        "fn add(a : i32, b : i32, c : i32) : i32 { return a + b + c; } \
             fn main() : void { let n = add(1, 2, 3); }"
    )
    .is_ok());
}

#[test]
fn test_function_return_type_mismatch() {
    let result = analyze_code(
        "fn getValue() : i32 { return \"not a number\"; } fn main() : void { let x = getValue(); }",
    );
    assert!(result.is_err());
}

#[test]
fn test_function_param_type_check() {
    let result = analyze_code(
        "fn process(n : i32) : void { Console::println(n); } \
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
             fn main() : void { let n = factorial(5); }"
    )
    .is_ok());
}

// ============ NESTED DECLARATION TESTS ============

#[test]
fn test_nested_function_declaration() {
    assert!(analyze_code(
        "fn outer() : void { \
               fn inner() : void { Console::println(\"inner\"); } \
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
                   Console::println(x); \
                 } \
                 Console::println(x); \
               } \
               Console::println(x); \
             }"
    )
    .is_ok());
}

// ============ NESTED FUNCTION TESTS ============

#[test]
fn test_nested_function_declaration_compiles() {
    // Nested `fn` inside another `fn` body should lower without error.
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
