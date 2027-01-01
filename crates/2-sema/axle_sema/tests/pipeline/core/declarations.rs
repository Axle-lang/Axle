//! Top-level + nested declarations + nested functions.

use axle_hir_core::naming;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};

use crate::error::ErrorCode;
use crate::{analyze_code, analyze_code_recovering};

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
fn test_class_supertype_tuple_errors() {
    // A non-named base in the `:` supertype list must produce a
    // diagnostic instead of being silently dropped.
    let result = analyze_code("class A : (i32, i32) { } fn main() : void { }");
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
    // A forward reference must resolve to the callee's declared return type,
    // not the `HirType::Unit` a signature-less lookup would give — the permissive
    // `hir_assignable` would mask that for any target. The mismatch between the
    // declared local type and the forward-resolved callee return (`string` vs
    // `i32`) must be detected.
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
fn test_trait_declaration() {
    assert!(analyze_code("trait Drawable { fn draw(self) : void; }").is_ok());
}

/// A trait-typed receiver resolves a contract method against the
/// trait's `methods` list (RTTI-backed dispatch), so `r.read()` on
/// `r : Reader` typechecks even though no class method table is consulted.
#[test]
fn test_trait_typed_receiver_resolves_contract_method() {
    let src = "trait Reader { fn read(self) : i32; } \
               class Mem : Reader { \
                   v : i32, \
                   Mem(v : i32) { self.v = v; } \
                   fn read(self) : i32 { return self.v; } \
               } \
               fn use_reader(r : Reader) : i32 { return r.read(); } \
               fn main() : void { let m : Mem = new Mem(1); let _ = use_reader(m); }";
    assert!(
        analyze_code(src).is_ok(),
        "a contract method on a trait-typed receiver must resolve"
    );
}

/// A method absent from the trait contract is rejected — the
/// trait path does not fall back to `method_not_found` on a class
/// table it never had (E0030).
#[test]
fn test_trait_typed_receiver_unknown_method_rejected() {
    let src = "trait Reader { fn read(self) : i32; } \
               class Mem : Reader { \
                   v : i32, \
                   Mem(v : i32) { self.v = v; } \
                   fn read(self) : i32 { return self.v; } \
               } \
               fn use_reader(r : Reader) : i32 { return r.write(); } \
               fn main() : void { let m : Mem = new Mem(1); let _ = use_reader(m); }";
    assert!(
        analyze_code(src).is_err(),
        "a method not in the trait contract must be rejected"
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
             fn main() : void { var n = add(1, 2, 3); }"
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
             fn main() : void { var n = factorial(5); }"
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
fn test_nested_struct_declaration_is_refused_with_a_diagnostic() {
    let errors = analyze_code(
        "fn main() : void { \
               struct Point { x : i32, y : i32 } \
             }",
    )
    .expect_err("a type declared inside a body is not part of the language surface");
    assert!(errors.iter().any(|e| e.code == ErrorCode::E0705));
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

// ── Class members: resolution order, and the one name clash it hides ──

/// A call resolves against the program, not against the reading order. Every
/// use below is written *above* the class it names — and each was refused
/// with `E0015 Method not found on type \`Later\`` until
/// `pre_passes::preregister_method_tables` installed the tables before any body
/// lowered.
#[test]
fn test_method_of_a_class_declared_later_resolves() {
    let src = "\
        class Early { \
            pub static fn viaStatic(n : i32) : i32 { return Later::inc(n); } \
            pub fn viaInstance(self, n : i32) : i32 { return Later::inc(n); } \
            pub fn viaLaterInstance(self, n : i32) : i32 { return new Later().twice(n); } \
        } \
        fn viaFree(n : i32) : i32 { return Later::inc(n); } \
        class Later { \
            Later() {} \
            pub static fn inc(n : i32) : i32 { return n + 1; } \
            pub fn twice(self, n : i32) : i32 { return n * 2; } \
        } \
        fn main() : void { }";
    let result = analyze_code(src);
    assert!(
        result.is_ok(),
        "a method resolves wherever its class sits: {:?}",
        result.err()
    );
}

/// A `static fn` an instance method of the same name **and arity** makes
/// unreachable is refused where it is written: `C::m(x)` builds a receiver
/// and calls the instance one, `c.m(x)` names it outright, so the static body
/// is code no call can name.
#[test]
fn test_static_shadowed_by_same_arity_instance_method_is_refused() {
    use crate::error::ErrorCode;
    let src = "\
        class C { \
            n : i32; \
            C() { self.n = 1; } \
            pub fn get(self, x : i32) : i32 { return self.n + x; } \
            pub static fn get(x : i32) : i32 { return 40 + x; } \
        } \
        fn main() : void { }";
    let errs = analyze_code(src).expect_err("an unreachable static must be refused");
    assert!(
        errs.iter().any(|e| e.code == ErrorCode::E0758),
        "expected E0758; got {errs:#?}"
    );
}

/// The same two names at **different** arity are an ordinary overload:
/// resolution reads the arguments the call writes, so both bodies stay
/// reachable. This is how a class offers a static verb beside an instance
/// one, and the refusal above must not reach it.
#[test]
fn test_static_and_instance_overload_by_arity_is_accepted() {
    let src = "\
        class C { \
            n : i32; \
            C() { self.n = 1; } \
            pub fn m(self, a : i32, b : i32) : i32 { return self.n + a + b; } \
            pub static fn m(a : i32) : i32 { return 40 + a; } \
        } \
        fn main() : void { }";
    let result = analyze_code(src);
    assert!(
        result.is_ok(),
        "arity separates the two, so both are callable: {:?}",
        result.err()
    );
}

/// Two instance overloads of one name are unaffected by the clash rule —
/// only a static/instance pair can be made unreachable by it.
#[test]
fn test_two_instance_overloads_of_one_name_are_accepted() {
    let src = "\
        class C { \
            pub fn f(self, a : i32) : i32 { return a; } \
            pub fn f(self, a : i32, b : i32) : i32 { return a + b; } \
        } \
        fn main() : void { }";
    let result = analyze_code(src);
    assert!(
        result.is_ok(),
        "instance overloads are ordinary: {:?}",
        result.err()
    );
}

/// A static called on a generic class given no type arguments is refused in
/// sema. Only an instantiation carries bodies, so the call named a symbol
/// nothing defines and the module failed LLVM's verifier — a fault with no
/// span, on a program sema had accepted.
#[test]
fn test_static_call_on_generic_template_is_refused() {
    use crate::error::ErrorCode;
    let src = "\
        class Box<T> { \
            v : T; \
            Box(v : T) { self.v = v; } \
            pub fn get(self) : T { return self.v; } \
            pub static fn kindName() : string { return \"box\"; } \
        } \
        fn main() : void { var n : i64 = Box::kindName().byteLength; }";
    let errs = analyze_code(src).expect_err("a template's static has no body to call");
    assert!(
        errs.iter().any(|e| e.code == ErrorCode::E0759),
        "expected E0759; got {errs:#?}"
    );
}

/// And the refusal reports once: the call's answer is poisoned, not `Unit`,
/// so a method read off it does not become a second diagnostic about a type
/// no source wrote (`method not found on \`<type error>\``).
#[test]
fn test_a_poisoned_receiver_reports_no_second_diagnostic() {
    use crate::error::ErrorCode;
    let src = "\
        class Box<T> { \
            v : T; \
            Box(v : T) { self.v = v; } \
            pub static fn kindName() : string { return \"box\"; } \
        } \
        fn main() : void { var b : bool = Box::kindName().equals(\"box\"); }";
    let errs = analyze_code(src).expect_err("the template call is still refused");
    assert!(
        !errs.iter().any(|e| e.code == ErrorCode::E0015),
        "no method-not-found on the poisoned answer; got {errs:#?}"
    );
}

/// The same through a type argument: the unknown name is the defect, and a method or
/// a field read off what it is an argument of says nothing more.
#[test]
fn test_a_receiver_over_an_unknown_type_reports_the_type_alone() {
    use crate::error::ErrorCode;
    for body in ["x.bump();", "let n = x.count;", "x.count = 1;"] {
        let src =
            format!("fn use_it(mut x : Shared<Ghost>) : void {{ {body} }} fn main() : void {{ }}");
        let errs = analyze_code(&src).expect_err("`Ghost` is declared nowhere");
        let codes: Vec<ErrorCode> = errs.iter().map(|e| e.code).collect();
        assert!(codes.contains(&ErrorCode::E0014), "{body}: {errs:#?}");
        assert!(
            codes.iter().all(|code| *code == ErrorCode::E0014),
            "one defect, one diagnostic for `{body}`; got {errs:#?}"
        );
    }
}

/// Pass 1 reserves a function slot for every impl-block method and pass 3
/// writes it. A target that does not resolve is not dispatchable, but its
/// slot is still written — once, with an explicit error body.
#[test]
fn test_impl_block_unresolved_target_slot_is_written_with_an_error_body() {
    let (program, errors) = analyze_code_recovering(
        "trait Doubler { fn double(self) : i32; } \
         impl Doubler for Ghost { fn double(self) : i32 { return 0; } } \
         fn main() : void { }",
    );
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0014),
        "the unresolved target is the reported defect: {errors:?}"
    );
    let key = naming::impl_method_fn("Doubler", "double", 0);
    let slot = program
        .functions
        .iter()
        .find(|f| f.name == key)
        .expect("pass 1 reserved a slot for the arm");
    assert!(
        matches!(
            slot.body.result.as_deref(),
            Some(HirExpr {
                kind: HirExprKind::Error,
                ..
            })
        ),
        "the reserved slot holds an explicit error body, not the placeholder"
    );
    assert!(
        program.impl_methods.iter().all(|m| m.function != slot.id),
        "an unresolved target dispatches nothing"
    );
}

#[test]
fn test_impl_block_answers_every_method_of_a_multi_method_trait() {
    let (program, errors) = analyze_code_recovering(
        "trait Two { fn a(self) : i32; fn b(self) : i32; } \
         impl Two for i32 { fn a(self) : i32 { return 1; } fn b(self) : i32 { return 2; } } \
         fn main() : void { }",
    );
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        program
            .impl_methods
            .iter()
            .filter(|m| m.receiver == HirType::I32)
            .map(|m| m.method.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "b"]
    );
}

#[test]
fn test_impl_block_unknown_method_is_e0781() {
    let (_program, errors) = analyze_code_recovering(
        "trait One { fn a(self) : i32; } \
         impl One for i32 { fn a(self) : i32 { return 1; } fn ghost(self) : i32 { return 2; } } \
         fn main() : void { }",
    );
    let refused: Vec<_> = errors
        .iter()
        .filter(|e| e.code == ErrorCode::E0781)
        .collect();
    assert_eq!(refused.len(), 1, "{errors:?}");
    assert!(
        refused[0].message.contains("ghost"),
        "{}",
        refused[0].message
    );
}

#[test]
fn test_impl_block_missing_method_is_e0782() {
    let (_program, errors) = analyze_code_recovering(
        "trait Two { fn a(self) : i32; fn b(self) : i32; } \
         impl Two for i32 { fn a(self) : i32 { return 1; } } fn main() : void { }",
    );
    let refused: Vec<_> = errors
        .iter()
        .filter(|e| e.code == ErrorCode::E0782)
        .collect();
    assert_eq!(refused.len(), 1, "{errors:?}");
    assert!(refused[0].message.contains("`b`"), "{}", refused[0].message);
}

#[test]
fn test_impl_block_duplicate_target_is_e0783() {
    let (_program, errors) = analyze_code_recovering(
        "trait One { fn a(self) : i32; } \
         impl One for i32 { fn a(self) : i32 { return 1; } } \
         impl One for i32 { fn a(self) : i32 { return 2; } } fn main() : void { }",
    );
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0783),
        "{errors:?}"
    );
}

#[test]
fn test_impl_block_duplicate_method_is_e0786() {
    let (_program, errors) = analyze_code_recovering(
        "trait One { fn a(self) : i32; } \
         impl One for i32 { fn a(self) : i32 { return 1; } fn a(self) : i32 { return 2; } } \
         fn main() : void { }",
    );
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0786),
        "{errors:?}"
    );
}

#[test]
fn test_impl_block_generic_trait_is_e0780() {
    let (_program, errors) = analyze_code_recovering(
        "trait Source<T> { fn pull(self) : T; } \
         impl Source<i32> for i32 { fn pull(self) : i32 { return 1; } } fn main() : void { }",
    );
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0780),
        "{errors:?}"
    );
}

#[test]
fn test_impl_block_for_a_trait_of_another_crate_is_e0800() {
    let (_program, errors) = analyze_code_recovering(
        "impl Closeable for i32 { fn close(self) : void ! IOException { } } \
         fn main() : void { }",
    );
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0800),
        "{errors:?}"
    );
}

#[test]
fn test_impl_block_method_with_another_signature_is_e0029() {
    let (_program, errors) = analyze_code_recovering(
        "trait One { fn a(self, n : i32) : i32; } \
         impl One for i32 { fn a(self, n : i64) : i32 { return 1; } } fn main() : void { }",
    );
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0029),
        "{errors:?}"
    );
}

#[test]
fn test_impl_block_method_reads_its_own_parameter_names() {
    let (_program, errors) = analyze_code_recovering(
        "trait Add { fn add(self, n : i32) : i32; } \
         impl Add for i32 { fn add(self, other : i32) : i32 { return self + other; } } \
         fn main() : void { }",
    );
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn test_impl_block_default_method_is_lowered_for_the_target() {
    let (program, errors) = analyze_code_recovering(
        "trait Named { fn name(self) : i32; fn label(self) : i32 { return self.name() + 1; } } \
         impl Named for i32 { fn name(self) : i32 { return 1; } } fn main() : void { }",
    );
    assert!(errors.is_empty(), "{errors:?}");
    assert!(
        program
            .impl_methods
            .iter()
            .any(|m| m.receiver == HirType::I32 && m.method == "label"),
        "the omitted default is lowered for i32"
    );
}

#[test]
fn test_impl_block_on_a_struct_of_the_crate_is_e0784_whatever_the_order() {
    let (_program, errors) = analyze_code_recovering(
        "trait Area { fn area(self) : i32; } \
         impl Area for Rect { fn area(self) : i32 { return 1; } } \
         struct Rect { w : i32; } fn main() : void { }",
    );
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0784),
        "{errors:?}"
    );
}

#[test]
fn test_impl_block_on_a_generic_struct_is_e0784() {
    let (_program, errors) = analyze_code_recovering(
        "trait One { fn a(self) : i32; } \
         impl One for Pair { fn a(self) : i32 { return 1; } } \
         struct Pair<T> { a : T; } fn main() : void { }",
    );
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0784),
        "{errors:?}"
    );
}

#[test]
fn test_impl_block_on_an_exception_is_refused_as_a_throwable() {
    let (_program, errors) = analyze_code_recovering(
        "exception Boom {} trait One { fn a(self) : i32; } \
         impl One for Boom { fn a(self) : i32 { return 1; } } fn main() : void { }",
    );
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0609),
        "{errors:?}"
    );
}

#[test]
fn test_impl_block_two_traits_one_method_bare_call_is_e0785() {
    let (_program, errors) = analyze_code_recovering(
        "trait A { fn run(self) : i32; } impl A for i32 { fn run(self) : i32 { return 1; } } \
         trait B { fn run(self) : i32; } impl B for i32 { fn run(self) : i32 { return 2; } } \
         fn main() : i32 { let n : i32 = 5; return n.run(); }",
    );
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0785),
        "{errors:?}"
    );
}

#[test]
fn test_impl_block_two_traits_one_method_name_without_a_bare_call_is_accepted() {
    let (_program, errors) = analyze_code_recovering(
        "trait A { fn run(self) : i32; } impl A for i32 { fn run(self) : i32 { return 1; } } \
         trait B { fn run(self) : i32; } impl B for i32 { fn run(self) : i32 { return 2; } } \
         fn main() : i32 { let n : i32 = 5; return A::run(n) + B::run(n); }",
    );
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn test_qualified_call_on_a_value_outside_the_trait_is_e0601() {
    let (_program, errors) = analyze_code_recovering(
        "trait A { fn run(self) : i32; } fn main() : i32 { let s = \"x\"; return A::run(s); }",
    );
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0601),
        "{errors:?}"
    );
}

#[test]
fn test_impl_block_unsupported_method_reserves_no_slot_and_still_satisfies_the_contract() {
    let (program, errors) = analyze_code_recovering(
        "trait P { fn run(self) : i32; fn stop(self) : i32; } \
         impl P for i32 { fn run(self) : i32 { return 1; } \
         fn stop(self) : i32 { unsupported \"no\" } } fn main() : void { }",
    );
    assert!(errors.is_empty(), "{errors:?}");
    let methods: Vec<_> = program
        .impl_methods
        .iter()
        .map(|m| m.method.as_str())
        .collect();
    assert_eq!(methods, vec!["run"]);
    assert!(
        program
            .functions
            .iter()
            .all(|f| f.name != naming::impl_method_fn("P", "stop", 0)),
        "an unsupported method has no function"
    );
}
