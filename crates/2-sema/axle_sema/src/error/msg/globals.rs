//! Top-level global (`const` / `let`) diagnostics: a global must be
//! initialised by a constant expression, and that constant must match
//! the declared type.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        global_requires_const_initializer(name: &str) = E0720,
        "Top-level global `{name}` must be initialised by a constant expression",
        hint = "Write a literal, an operator over constants, or the name of another constant, e.g. `const PAGE : i32 = 2 * 8;`. A function call is not a constant."
    );

    def_error!(
        global_const_not_a_constant(reader: &str, name: &str) = E0720,
        "Constant `{reader}` reads `{name}`, which is not a constant",
        hint = "A constant is folded at compile time, so it may name only other constants. A function, a local, a parameter, a `let mut` global or a misspelt name is not one."
    );

    def_error!(
        global_const_cycle(name: &str) = E0720,
        "Top-level constant `{name}` is defined in terms of itself",
        hint = "A constant is folded at compile time, so it cannot depend on a value that depends on it."
    );

    def_error!(
        const_operand_mismatch(name: &str, op: &str, lhs: &str, rhs: &str) = E0001,
        "Constant `{name}`: `{lhs}` and `{rhs}` cannot meet under `{op}`",
        hint = "Both operands of a constant operator are typed as two locals of those types would be: write the conversion the language asks for, or change one operand's declared type."
    );

    def_error!(
        global_type_mismatch(name: &str, expected: &str, found: &str) = E0001,
        "Top-level global `{name}` is declared `{expected}` but its initializer is `{found}`"
    );
}
