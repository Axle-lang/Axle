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
        "`throw new {exception}(...)` raises a checked exception that is \
         neither caught nor declared in this function's `throws` clause",
        hint = "Wrap the `throw` in a `try {{ … }} catch ({exception} e) {{ … }}` \
                block, or add `throws {exception}` to the enclosing function signature."
    );

    def_error!(
        throw_non_exception(name: &str) = E0001,
        "`throw new {name}(...)` targets a class that does not derive from `Exception`",
        hint = "Only classes whose base chain reaches `Exception` (or one of its \
                subclasses — `IOException`, `RuntimeException`, …) are valid throw \
                payloads. Declare `class {name} extends Exception {{ ... }}` (or a \
                more specific subclass)."
    );

    def_error!(
        catch_non_throwable(name: &str) = E0001,
        "`catch ({name} e)` targets a type that does not derive from `Exception`",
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
