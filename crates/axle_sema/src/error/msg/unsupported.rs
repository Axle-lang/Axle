//! Diagnostics for HIR shapes that codegen doesn't yet lower.
//!
//! Sema's `checks::unsupported_features` walker fires these so the
//! user sees a span-pointed error at the source location, instead of
//! a blank `CodegenError::Unsupported` at link time. Codes E0700-
//! E0705 are reserved for "feature parsed + sema-typed but no LLVM
//! lowering yet". Codegen treats these variants as
//! `internal_err(*_LEAKED_PAST_SEMA)`, so a sema-clean compilation
//! never reaches them.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        lambda_not_implemented() = E0700,
        "capturing `self` or a nested capturing closure is not yet supported",
        hint = "A lambda may capture an enclosing local or parameter by value \
                (a scalar), but it cannot capture `self`, and a capturing \
                lambda cannot be nested inside another lambda. Pass the value \
                you need as a parameter instead; these cases are queued."
    );

    def_error!(
        closure_capture_owning_value() = E0731,
        "a lambda cannot yet capture an owning or non-scalar value by value",
        hint = "Today a lambda captures only by-value scalars (`i32`, `f64`, \
                `bool`, …). Capturing a `string`, an array, a class instance, \
                or another owning value is queued. Pass it as a parameter, or \
                capture a scalar derived from it."
    );

    def_error!(
        closure_capture_shared() = E0732,
        "a lambda cannot yet capture a `Shared<T>` value",
        hint = "Capturing a reference-counted `Shared<T>` needs co-ownership \
                tracking, which is queued. Pass the `Shared<T>` as a parameter \
                to the lambda instead."
    );

    def_error!(
        closure_capture_written() = E0733,
        "cannot assign to a captured variable — captures are by value",
        hint = "A lambda captures an enclosing binding by copying its value, so \
                a write inside the lambda would not be visible outside it. \
                Return the new value from the lambda, or operate on a \
                parameter you pass in."
    );

    def_error!(
        closure_in_concurrency() = E0734,
        "a capturing closure cannot yet cross a `spawn` or `await`",
        hint = "A closure's captured environment is owned by the creating \
                frame, so passing it to `spawn` or holding it live across \
                `await` could outlive that frame. Pass the captured values as \
                explicit arguments instead; this case is queued."
    );

    def_error!(
        lambda_param_type_unresolved() = E0730,
        "cannot infer the type of a lambda parameter",
        hint = "Annotate the parameters (`(x : i32, y : i32) => …`), or pass \
                the lambda where its function type is known (a call argument \
                against a `(T, T) => …` parameter, or a typed `let`)."
    );

    def_error!(
        async_block_not_implemented() = E0701,
        "`async {{ ... }}` blocks are not yet implemented at expression position",
        hint = "Use `spawn fn(args)` to schedule work on a worker thread \
                and `task.join()` to retrieve the result. \
                Inline `async` blocks require coroutine state-machine \
                lowering, which is queued."
    );

    def_error!(
        try_resources_not_implemented() = E0703,
        "`try (resource) {{ ... }}` (try-with-resources) is not yet implemented",
        hint = "Manage the resource manually — acquire before the try, \
                release in a `defer` or in a `catch e : E` arm. RAII-style \
                resource cleanup is queued."
    );

    def_error!(
        nested_type_not_implemented(kind: &str) = E0705,
        "nested {kind} declaration inside a function body is not yet implemented",
        hint = "Move the type to module scope. Only nested `fn` is \
                lifted to a top-level item today; nested `class` / \
                `struct` / `trait` / `enum` are queued."
    );

    def_error!(
        spawn_native_fn() = E0710,
        "`spawn` cannot schedule a native function",
        hint = "Native (`#[axle_native]`) functions use a Rust-side ABI \
                that doesn't match the spawn thunk's argument unpack. \
                Wrap the call in an Axle function and `spawn` that wrapper."
    );

    def_error!(
        spawn_handle_class_method() = E0711,
        "`spawn` cannot schedule a method on a stdlib handle class",
        hint = "Stdlib handle classes use an i32-handle ABI that doesn't \
                match the spawn thunk's pointer-typed receiver. Wrap the \
                method call in an Axle function and `spawn` that wrapper."
    );

    def_error!(
        spawn_handle_class_ctor() = E0712,
        "`spawn new T(...)` is not supported when `T` is a stdlib handle class",
        hint = "Stdlib handle classes are constructed via an i32-handle ABI. \
                Construct the value on the calling thread, then `spawn` an \
                Axle function that uses it."
    );

    def_error!(
        spawn_target_not_direct() = E0713,
        "`spawn` requires a direct function / method call or `new ClassName(...)`",
        hint = "Wrap the expression in an Axle function and `spawn fn(args)`. \
                Constructor / lambda / import targets are not \
                currently lowered by the spawn thunk generator."
    );

    def_error!(
        spawn_builtin() = E0713,
        "builtin functions cannot be spawned",
        hint = "Wrap the builtin in a named Axle function and spawn that: \
                `fn task() : void {{ Console::println(...); }}` then \
                `spawn task()`. Builtins have no thunk-compatible symbol \
                to schedule on a worker thread."
    );
}
