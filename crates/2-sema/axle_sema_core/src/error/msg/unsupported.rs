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
//! declarer surface. E0709 differs in kind: a trait-typed field *is*
//! lowered by codegen (to an object pointer), just without the dropped
//! ownership / value-box semantics — so it has no `*_LEAKED_PAST_SEMA`
//! counterpart; sema rejects it before that leak / miscompile ships.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        lambda_not_implemented() = E0700,
        "This lambda captures `self`, or is written inside a lambda that captures \
         something, which is not supported",
        hint = "A lambda can copy a number, a `bool`, a `char` or a `Shared<T>` handle \
                from the function around it. Pass anything else as a parameter, or copy \
                the field into a variable first and use the variable."
    );

    def_error!(
        closure_capture_owning_value() = E0731,
        "A lambda captures only numbers, `bool`, `char` and `Shared<T>` handles",
        label = "captures a value that is not a scalar",
        hint = "Pass a `string`, an array or an object as a parameter of the lambda, or \
                share the object with `share new …` and capture the handle."
    );

    def_error!(
        closure_capture_written() = E0733,
        "A lambda cannot change a variable from outside: it has a copy of it",
        label = "assigned inside the lambda",
        hint = "Return the new value from the lambda, and assign it outside."
    );

    def_error!(
        closure_in_concurrency() = E0734,
        "A lambda that captures variables cannot be used across a `spawn` or an `await`",
        hint = "The variables belong to this function, and the task may run longer. \
                Launch a named function, and pass it the values as arguments."
    );

    def_error!(
        function_value_in_launch_operand(found: &str) = E0734,
        "`{found}` holds a function, which cannot be handed to a task",
        hint = "The function may use variables of the place that created it, which can be \
                gone when the task runs. Pass the values it needs, and call a named \
                function inside the task."
    );

    def_error!(
        by_address_function_as_value(function: &str, parameter: &str) = E0792,
        "`{function}` cannot be used as a value, because its `mut` parameter \
         `{parameter}` changes the caller's struct",
        hint = "Called through a value, a function receives copies, so the change would \
                be lost. Call `{function}` directly, or use a function that takes the \
                struct and returns the new one."
    );

    def_error!(
        lambda_param_type_unresolved() = E0730,
        "The type of a parameter of this lambda is not known",
        hint = "Write it: `(x : i32, y : i32) => …`. It is known without that when the \
                lambda is an argument whose parameter has a function type, or is stored in \
                a variable declared with one."
    );

    def_error!(
        nested_type_not_implemented(kind: &str) = E0705,
        "A {kind} cannot be declared inside a function body",
        hint = "Move it to the top level of the file. Only a `fn` can be declared inside \
                a function."
    );

    def_error!(
        declaration_not_allowed_here(kind: &str) = E0705,
        "A {kind} is not allowed here",
        hint = "Move a type or a `use` to the top level of the file. A function body \
                declares only names, with `let` or `var`, and these need a block `{{ … }}` \
                around them."
    );

    def_error!(
        trait_typed_field_unlowered(field: &str, trait_name: &str) = E0709,
        "Field `{field}` has the trait type `{trait_name}`, and a field cannot hold an \
         object through a trait yet",
        hint = "Declare the field with the class it holds (`{field} : MyClass`), or with \
                `Shared<MyClass>` if several owners hold the object. Through the trait, \
                the object would never be released. A number or a struct can be stored \
                this way."
    );

    def_error!(
        spawn_native_fn() = E0710,
        "`spawn` cannot launch an `extern` function",
        hint = "Call it from a function of your own, and `spawn` that one."
    );

    def_error!(
        spawn_handle_class_method() = E0711,
        "`spawn` cannot launch a method of this library class",
        hint = "Call it from a function of your own, and `spawn` that one."
    );

    def_error!(
        spawn_handle_class_ctor() = E0712,
        "`spawn new T(…)` does not work with this library class",
        hint = "Create the object here with `new`, or inside a function that you `spawn`."
    );

    def_error!(
        spawn_target_not_direct() = E0713,
        "`spawn` needs a direct call to a function or method, or `new ClassName(...)`",
        label = "not a direct call",
        hint = "Put the code in a named function, and write `spawn name(args)`. A lambda \
                cannot be spawned directly."
    );

    def_error!(
        spawn_builtin() = E0713,
        "`spawn` cannot launch a builtin function",
        hint = "Call it from a function of your own, `fn task() : void {{ … }}`, and \
                write `spawn task()`."
    );
}
