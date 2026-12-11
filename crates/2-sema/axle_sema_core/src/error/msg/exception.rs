//! Exception-related diagnostics — unhandled throws (at a call, at a throw,
//! at the verb consuming a handle, and where a handle leaves its function),
//! stdlib metadata drift.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        unhandled_exception_from_call(callee: &str, exception: &str) = E0005,
        "call to `{callee}` may raise `{exception}`, which is neither caught \
         nor declared in this function's `!` error set",
        hint = "Catch it with `try {{ … }} catch e : {exception} {{ … }}`, or add \
                `! {exception}` to the enclosing function's return type."
    );

    def_error!(
        unhandled_exception_from_await(callee: &str, exception: &str) = E0005,
        "consuming this handle may raise `{exception}`, thrown by `{callee}`, which \
         is neither caught here nor declared in this function's `!` error set",
        hint = "A task or an `async fn` raises where its handle is consumed, not where \
                it was launched. Wrap the `await` (or `.timeout(ms)`) in \
                `try {{ … }} catch e : {exception} {{ … }}`, or add `! {exception}` to \
                the enclosing function's return type."
    );

    def_error!(
        handle_exception_escapes(callee: &str, exception: &str) = E0005,
        "a handle that may raise `{exception}`, thrown by `{callee}`, leaves this \
         function, which does not declare `{exception}` in its `!` error set",
        hint = "The exception surfaces wherever the handle is consumed, out of this \
                function's sight, so no `catch` here covers it. Add `! {exception}` to \
                the function's return type so its callers answer for it, or consume \
                the handle here."
    );

    def_error!(
        unhandled_thrown_checked(exception: &str) = E0005,
        "`throw {exception}(...)` raises an exception that is neither caught \
         nor declared in this function's `!` error set",
        hint = "Wrap the `throw` in a `try {{ … }} catch e : {exception} {{ … }}` \
                block, or add `! {exception}` to the enclosing function's return type."
    );

    def_error!(
        throw_non_exception(name: &str) = E0001,
        "`throw {name}(...)` targets a class that does not derive from `Exception`",
        hint = "Only classes whose base chain reaches `Exception` (or one of its \
                subclasses — `IOException`, `RuntimeException`, …) are valid throw \
                payloads. Declare it with `exception {name} {{ … constructor(...) {{ … }} }}` \
                (an `exception` declares its fields and constructor in its body), \
                or extend a more specific exception."
    );

    def_error!(
        throw_new_redundant(name: &str) = E0001,
        "redundant `new` in throw position — write `throw {name}(...)`",
        hint = "In throw position a call to an exception class constructs and \
                throws it, so `new` is redundant and not accepted here."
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
        "`catch e : {name}` targets a type that does not derive from `Exception`",
        hint = "Only classes whose base chain reaches `Exception` can be \
                caught. Replace the catch type with `Exception` (or a \
                checked subclass like `IOException`)."
    );

    def_error!(
        catch_expr_type_mismatch(expected: &str, actual: &str) = E0001,
        "the `catch` handler yields `{actual}` but the expression it guards \
         produces `{expected}` — both arms of a `catch` expression must agree",
        hint = "Make the handler's final expression a `{expected}`, or exit the \
                handler with `return` / `throw`."
    );

    def_error!(
        catch_expr_no_value() = E0001,
        "the `catch` handler neither produces a value nor exits",
        hint = "End the handler block with an expression of the guarded type \
                (its value replaces the failed call), or exit with `return` / `throw`."
    );

    def_error!(
        stdlib_method_missing_metadata(method: &str, class: &str, module: &str) = E0015,
        "stdlib method `{method}` declared by class `{class}` is missing \
         from module `{module}`'s metadata — method will not be registered"
    );
}
