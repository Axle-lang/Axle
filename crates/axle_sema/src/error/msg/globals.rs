//! Top-level global (`const` / `let`) diagnostics: a global must be
//! initialised by a constant expression, and that constant must match
//! the declared type.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        global_requires_const_initializer(name: &str) = E0720,
        "Top-level global `{name}` must be initialised by a constant expression",
        hint = "Use a literal (optionally negated), e.g. `const MAX : i32 = 800;`."
    );

    def_error!(
        global_type_mismatch(name: &str, expected: &str, found: &str) = E0001,
        "Top-level global `{name}` is declared `{expected}` but its initializer is `{found}`"
    );
}
