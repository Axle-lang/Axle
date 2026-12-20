//! Top-level global (`const` / `let`) diagnostics: a global must be
//! initialised by a constant expression, and that constant must match
//! the declared type.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        global_requires_const_initializer(name: &str) = E0720,
        "Top-level global `{name}` must be initialised by a constant expression",
        label = "not a constant expression",
        hint = "Initialise it with a literal, an operator over constants, or another constant's name, as in `const PAGE : i32 = 2 * 8;`. A function call is not a constant."
    );

    def_error!(
        global_const_not_a_constant(reader: &str, name: &str) = E0720,
        "Constant `{reader}` reads `{name}`, which is not a constant",
        label = "not a constant",
        hint = "Read only other constants here. A function, a local, a parameter, a `var` global or a misspelt name is not a constant."
    );

    def_error!(
        global_const_cycle(name: &str) = E0720,
        "Top-level constant `{name}` is defined in terms of itself",
        hint = "Give one constant in the cycle a literal value, so that the others can be folded from it."
    );

    def_error!(
        const_operand_mismatch(name: &str, op: &str, lhs: &str, rhs: &str) = E0001,
        "Constant `{name}`: `{lhs}` and `{rhs}` cannot meet under `{op}`",
        hint = "Convert one operand with `as` so both have the same type, or change the declared type of one of them."
    );

    def_error!(
        global_type_mismatch(name: &str, expected: &str, found: &str) = E0001,
        "Top-level global `{name}` is declared `{expected}`, but its initializer is `{found}`",
        label = "this is a `{found}`",
        hint = "Write a value of type `{expected}`, or change the declared type to `{found}`."
    );
}
