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
        stdlib_method_missing_metadata(method: &str, class: &str, module: &str) = E0015,
        "stdlib method `{method}` declared by class `{class}` is missing \
         from module `{module}`'s metadata — method will not be registered"
    );
}
