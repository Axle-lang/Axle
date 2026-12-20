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
        "Consuming this handle may raise `{exception}`, thrown by `{callee}`, which \
         this function neither catches nor declares",
        label = "the handle is consumed here",
        hint = "The exception is raised where the handle is consumed, not where the \
                task was launched. Wrap the `await` (or `.timeout(ms)`) in \
                `try {{ … }} catch e : {exception} {{ … }}`, or add `! {exception}` to \
                the enclosing function's return type."
    );

    def_error!(
        handle_exception_escapes(callee: &str, exception: &str) = E0005,
        "A handle that may raise `{exception}`, thrown by `{callee}`, leaves this \
         function, which does not declare `{exception}` in its `!` error set",
        hint = "The exception surfaces wherever the handle is consumed, out of this \
                function's sight, so no `catch` here covers it. Add `! {exception}` to \
                the function's return type so its callers answer for it, or consume \
                the handle here."
    );

    def_error!(
        handle_exception_abandoned(callee: &str, exception: &str) = E0005,
        "The handle of a task that may raise `{exception}`, thrown by `{callee}`, \
         dies without being consumed, so the exception is lost",
        hint = "A task whose handle is dropped has nobody to receive its exception, and \
                the runtime discards it. `await` the handle under \
                `try {{ … }} catch e : {exception} {{ … }}`, or catch `{exception}` inside \
                `{callee}` so that it no longer declares it."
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
        "`throw {name}(...)` throws a class that is not an exception",
        label = "`{name}` is not an exception",
        hint = "Only a class that extends `Exception`, or one of its subclasses such \
                as `IOException`, can be thrown. Declare `{name}` with `exception \
                {name} {{ … }}`, or extend a more specific exception."
    );

    def_error!(
        throw_new_redundant(name: &str) = E0001,
        "`new` is not written in a `throw`, because `throw {name}(...)` already builds the exception",
        label = "`new` is redundant here",
        hint = "Write `throw {name}(...)`. A `throw` builds the exception class it names."
    );

    def_error!(
        class_extends_exception_forbidden(name: &str) = E0001,
        "`class {name}` cannot extend `Exception` (or one of its subclasses) — \
         declare it with `exception {name} {{ … }}` instead",
        hint = "An `exception` declares its fields and constructor in its body \
                (`exception {name} {{ … constructor(...) {{ … }} }}`) and is the one \
                way to declare an exception type; `class … extends Exception` is \
                not accepted."
    );

    def_error!(
        exception_extends_class_forbidden(name: &str, base: &str) = E0001,
        "`exception {name}` cannot extend `class {base}` — an exception derives \
         an exception",
        hint = "The throwable hierarchy is rooted at `Exception`, which derives \
                nothing. Extend `Exception` or one of its subclasses, or drop the \
                `: {base}` clause to derive `Exception` implicitly."
    );

    def_error!(
        exception_message_slot(name: &str, found: &str) = E0001,
        "`exception {name}` starts with a `{found}` field, but an exception's first \
         field is its `message : string`",
        hint = "The throw path reads the first field as the message and the \
                catch releases it as a string. Declare `message : string;` before \
                every other field of `exception {name}`, or drop the redeclaration \
                to inherit `message` from the base."
    );

    def_error!(
        exception_cannot_be_generic(name: &str) = E0001,
        "`exception {name}` cannot be generic — an exception carries no type \
         parameters",
        hint = "Remove the `<…>` from `exception {name}`. An exception is a fixed \
                throwable type; give its fields concrete types, or use a `class` / \
                `struct` if you genuinely need generics."
    );

    def_error!(
        catch_non_throwable(name: &str) = E0001,
        "`catch e : {name}` catches a type that is not an exception",
        label = "`{name}` is not an exception",
        hint = "Catch `Exception`, or a subclass such as `IOException`, in its place."
    );

    def_error!(
        catch_expr_type_mismatch(expected: &str, actual: &str) = E0001,
        "The `catch` handler yields `{actual}` but the expression it guards \
         produces `{expected}` — both arms of a `catch` expression must agree",
        hint = "Make the handler's final expression a `{expected}`, or exit the \
                handler with `return` / `throw`."
    );

    def_error!(
        catch_expr_no_value() = E0001,
        "The `catch` handler neither produces a value nor exits",
        hint = "End the handler with a value of the guarded type, which replaces the \
                failed call, or exit with `return` or `throw`."
    );

    def_error!(
        stdlib_method_missing_metadata(method: &str, class: &str, module: &str) = E0015,
        "Stdlib method `{method}` of class `{class}` is missing from the metadata of module `{module}`, so it is not registered",
        hint = "This is a compiler bug, not a mistake in your program: report it with the program that triggered it."
    );
}
