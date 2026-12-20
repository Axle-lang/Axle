//! Diagnostics for HIR shapes the parser accepts but codegen cannot
//! correctly lower — the "feature parsed + sema-typed but no LLVM
//! lowering" family (E0700-E0713).
//!
//! Most are fired by `checks::unsupported_features` so the user sees a
//! span-pointed error at the source location instead of a blank
//! `CodegenError::Unsupported` at link time; for those, codegen treats
//! the variant as `internal_err(*_LEAKED_PAST_SEMA)`, so a sema-clean
//! compilation never reaches it. A few ride other checks that need a
//! later analysis: the `spawn` codes (E0710-E0713) come from the
//! concurrency checks, and E0709 (trait-typed field) from
//! `hir_checks::trait_field_gate`, which needs the `trait_dispatch_rows`
//! implementor surface. E0709 differs in kind: a trait-typed field *is*
//! lowered by codegen (to an object pointer), just without the dropped
//! ownership / value-box semantics — so it has no `*_LEAKED_PAST_SEMA`
//! counterpart; sema rejects it before that leak / miscompile ships.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        lambda_not_implemented() = E0700,
        "Capturing `self` or a nested capturing closure is not supported",
        hint = "A lambda may capture an enclosing local or parameter by value \
                (a scalar), but it cannot capture `self`, and a capturing \
                lambda cannot be nested inside another lambda. Pass the value \
                you need as a parameter instead."
    );

    def_error!(
        closure_capture_owning_value() = E0731,
        "A lambda cannot capture an owning or non-scalar value by value",
        label = "captures a value that is not a scalar",
        hint = "A lambda captures only scalars such as `i32`, `f64` or `bool`, and \
                `Shared<T>` handles. Pass a `string`, an array, a class instance or \
                another owning value as a parameter, or capture a scalar derived \
                from it."
    );

    def_error!(
        closure_capture_written() = E0733,
        "Cannot assign to a captured variable, because captures are by value",
        label = "assigned inside the lambda",
        hint = "A lambda captures an enclosing binding by copying its value, so \
                a write inside the lambda would not be visible outside it. \
                Return the new value from the lambda, or operate on a \
                parameter you pass in."
    );

    def_error!(
        closure_in_concurrency() = E0734,
        "A capturing closure cannot cross a `spawn` or `await`",
        hint = "A closure's captured environment is owned by the creating \
                frame, so passing it to `spawn` or holding it live across \
                `await` could outlive that frame. Pass the captured values as \
                explicit arguments instead."
    );

    def_error!(
        function_value_in_launch_operand(found: &str) = E0734,
        "`{found}` holds a function value, which may carry a captured environment \
         across `spawn`",
        hint = "A closure's environment is owned by the frame that built it, and a \
                field holding the closure crosses with the value. Pass the captured \
                values, or the name of a function, as explicit arguments instead."
    );

    def_error!(
        by_address_function_as_value(function: &str, parameter: &str) = E0792,
        "`{function}` cannot be used as a value: its `mut` parameter `{parameter}` takes \
         the caller's struct by address",
        hint = "A call through a function value hands every argument over by value, so \
                the callee would write a copy and the caller would never see it. Call \
                `{function}` directly, or give the function value a function that takes \
                the struct by value."
    );

    def_error!(
        lambda_param_type_unresolved() = E0730,
        "Cannot infer the type of a lambda parameter",
        hint = "Annotate the parameters (`(x : i32, y : i32) => …`), or pass \
                the lambda where its function type is known (a call argument \
                against a `(T, T) => …` parameter, or a typed `let`)."
    );

    def_error!(
        async_block_not_implemented() = E0701,
        "`async {{ ... }}` blocks are not supported in an expression",
        label = "`async` block used as a value",
        hint = "Put the work in a named `async fn`, and `await` its call. To run \
                work on a worker thread, `spawn fn(args)` it and `await` the \
                resulting `Future<T>`."
    );

    def_error!(
        nested_type_not_implemented(kind: &str) = E0705,
        "A {kind} cannot be declared inside a function body",
        hint = "Move the type to module scope. Only a nested `fn` is \
                lifted to a top-level item."
    );

    def_error!(
        declaration_not_allowed_here(kind: &str) = E0705,
        "A {kind} is not allowed here",
        hint = "A function body binds names with `let` and `let (a, b) = …`; \
                `use` and type declarations belong at module scope, and a \
                destructuring binding needs a statement list to expand into."
    );

    def_error!(
        trait_typed_field_unlowered(field: &str, trait_name: &str) = E0709,
        "Field `{field}` has trait type `{trait_name}`, and a class stored in a \
         trait-typed field is not supported",
        hint = "A trait-typed field drops its `own` / `shared` qualifier during \
                lowering, so a class object stored in it would leak (an `own` \
                field is never freed, a `shared` one never refcounted). Give \
                the field a concrete class type (`{field} : FileInputStream`), \
                or a shared handle (`{field} : Shared<SomeClass>`). Boxing a \
                primitive / value type into a trait field is supported; a class \
                implementer is not."
    );

    def_error!(
        spawn_native_fn() = E0710,
        "`spawn` cannot schedule a native function",
        hint = "Wrap the native function in an Axle function, and `spawn` that \
                wrapper instead."
    );

    def_error!(
        spawn_handle_class_method() = E0711,
        "`spawn` cannot run a method of a stdlib handle class",
        hint = "Wrap the method call in an Axle function, and `spawn` that function \
                instead."
    );

    def_error!(
        spawn_handle_class_ctor() = E0712,
        "`spawn new T(...)` is not supported when `T` is a stdlib handle class",
        hint = "Create the value on the calling task, and `spawn` an Axle function \
                that uses it."
    );

    def_error!(
        spawn_target_not_direct() = E0713,
        "`spawn` needs a direct call to a function or method, or `new ClassName(...)`",
        label = "not a direct call",
        hint = "Wrap the expression in a named Axle function, and `spawn` that function \
                with its arguments, as in `spawn fn(args)`. A lambda or an imported \
                name cannot be spawned directly."
    );

    def_error!(
        spawn_builtin() = E0713,
        "Builtin functions cannot be spawned",
        hint = "Wrap the builtin in a named Axle function, as in `fn task() : void {{ \
                Console::println(...); }}`, and `spawn task()` instead."
    );
}
