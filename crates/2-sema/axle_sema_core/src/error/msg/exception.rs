//! Exception-related diagnostics — unhandled throws (at a call, at a throw,
//! at the verb consuming a handle, and where a handle leaves its function),
//! stdlib metadata drift.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        unhandled_exception_from_call(callee: &str, exception: &str) = E0005,
        "Call to `{callee}` may raise `{exception}`, which this function neither catches nor declares",
        label = "this call can throw `{exception}`",
        hint = "Wrap the call in `try {{ … }} catch e : {exception} {{ … }}`, or add \
                `! {exception}` to the enclosing function's return type."
    );

    def_error!(
        unhandled_exception_from_await(callee: &str, exception: &str) = E0005,
        "Awaiting this future may raise `{exception}`, thrown by `{callee}`, which this \
         function neither catches nor declares",
        label = "the future is awaited here",
        hint = "The exception is raised by the `await`, not where the task was launched. \
                Wrap the `await` (or `await f.timeout(ms)`) in `try {{ … }} catch e : \
                {exception} {{ … }}`, or add `! {exception}` to the return type of the \
                enclosing function."
    );

    def_error!(
        handle_exception_escapes(callee: &str, exception: &str) = E0005,
        "This future may raise `{exception}`, thrown by `{callee}`, and leaves a function \
         that does not declare it",
        hint = "The exception is raised where the future is awaited, so no `catch` in \
                this function can handle it. Add `! {exception}` to the return type of the \
                function, so that its callers know, or await the future here."
    );

    def_error!(
        handle_exception_abandoned(callee: &str, exception: &str) = E0005,
        "This future may raise `{exception}`, thrown by `{callee}`, and nothing awaits \
         it, so the exception would be lost",
        hint = "Await it inside `try {{ … }} catch e : {exception} {{ … }}`, or catch \
                `{exception}` inside `{callee}`, so that it no longer declares it."
    );

    def_error!(
        unhandled_thrown_checked(exception: &str) = E0005,
        "`throw {exception}(...)` raises an exception that this function neither catches nor declares",
        label = "thrown here",
        hint = "Wrap the `throw` in a `try {{ … }} catch e : {exception} {{ … }}` \
                block, or add `! {exception}` to the enclosing function's return type."
    );

    def_error!(
        throw_non_exception(name: &str) = E0001,
        "Only an exception can be thrown, and `{name}` is not one",
        label = "`{name}` is not an exception",
        hint = "Declare it `exception {name} {{ … }}` instead of `class {name}`, or throw \
                an existing one, such as `IOException`. An exception may extend a more \
                precise one: `exception {name} extends IOException`."
    );

    def_error!(
        throw_new_redundant(name: &str) = E0001,
        "`new` is not written in a `throw`, because `throw {name}(...)` already builds the exception",
        label = "`new` is redundant here",
        hint = "Write `throw {name}(...)`. A `throw` builds the exception class it names."
    );

    def_error!(
        class_extends_exception_forbidden(name: &str) = E0001,
        "`class {name}` cannot extend an exception",
        hint = "Write `exception {name} {{ … }}`: it is the one way to declare an \
                exception, and it takes fields and a constructor like a class."
    );

    def_error!(
        exception_extends_class_forbidden(name: &str, base: &str) = E0001,
        "`exception {name}` cannot extend `{base}`, which is a class",
        hint = "Extend `Exception` or another exception, or remove `extends {base}`: an \
                exception extends `Exception` by default."
    );

    def_error!(
        exception_message_slot(name: &str, found: &str) = E0001,
        "The first field of `exception {name}` must be `message : string`, but it is a \
         `{found}`",
        hint = "Move `message : string;` before every other field, or remove it to \
                inherit the one every exception has. The first field is what a `catch` \
                reads as the message."
    );

    def_error!(
        exception_cannot_be_generic(name: &str) = E0001,
        "`exception {name}` cannot take type parameters",
        hint = "Remove the `<…>` and give the fields concrete types. Use a `class` or a \
                `struct` if you need type parameters."
    );

    def_error!(
        catch_non_throwable(name: &str) = E0001,
        "`catch e : {name}` catches a type that is not an exception",
        label = "`{name}` is not an exception",
        hint = "Catch `Exception`, or a subclass such as `IOException`, in its place."
    );

    def_error!(
        catch_expr_type_mismatch(expected: &str, actual: &str) = E0001,
        "This `catch` gives a `{actual}`, but the call it guards gives a `{expected}`",
        hint = "End the `catch` block with a value of type `{expected}`, or leave it with \
                `return` or `throw`."
    );

    def_error!(
        catch_expr_no_value() = E0001,
        "This `catch` gives no value to replace the call that failed",
        hint = "End the block with a value of the type of the call, or leave it with \
                `return` or `throw`."
    );

    def_error!(
        stdlib_method_missing_metadata(method: &str, class: &str, module: &str) = E0015,
        "Stdlib method `{method}` of class `{class}` is missing from the metadata of module `{module}`, so it is not registered",
        hint = "This is a compiler bug, not a mistake in your program: report it with the program that triggered it."
    );
}
