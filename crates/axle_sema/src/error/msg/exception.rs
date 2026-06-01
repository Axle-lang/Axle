//! Exception-related diagnostics — unhandled throws, stdlib metadata
//! drift.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        unhandled_exception_from_call(callee: &str, exception: &str) = E0005,
        "Call to `{callee}` may throw `{exception}`, which is neither \
         caught nor declared in this function's `throws` clause."
    );

    def_error!(
        unhandled_thrown_checked(exception: &str) = E0005,
        "`throw {exception}(...)` raises a checked exception that is \
         neither caught nor declared in this function's `throws` clause",
        hint = "Wrap the `throw` in a `try {{ … }} catch e : {exception} {{ … }}` \
                block, or add `throws {exception}` to the enclosing function signature."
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
        catch_non_throwable(name: &str) = E0001,
        "`catch e : {name}` targets a type that does not derive from `Exception`",
        hint = "Only classes whose base chain reaches `Exception` can be \
                caught. Replace the catch type with `Exception` (or a \
                checked subclass like `IOException`)."
    );

    def_error!(
        stdlib_method_missing_metadata(method: &str, class: &str, module: &str) = E0015,
        "stdlib method `{method}` declared by class `{class}` is missing \
         from module `{module}`'s metadata — method will not be registered"
    );
}
