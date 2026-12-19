//! Diagnostics of the written numeric conversions: `T::from(x)`, `T::clamp(x)`,
//! `T::exact(x)` and the `T::MIN` / `T::MAX` bounds (`E0815`–`E0819`).

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        conversion_source_not_numeric(target: &str, call: &str, found: &str) = E0815,
        "`{target}::{call}` converts a number, but this argument is a `{found}`",
        label = "a `{found}`, not a number",
        hint = "Pass an integer or a float. A character converts through its `code` member, as in `c.code`, and a `string` is parsed with its own methods."
    );

    def_error!(
        primitive_type_member_unknown(target: &str, member: &str) = E0816,
        "`{target}` has no member `{member}`",
        hint = "A numeric type offers `from`, `clamp` and `exact` as conversions, and an integer \
                type `MIN` and `MAX` as bounds. `char` offers `from`."
    );

    def_error!(
        primitive_type_not_a_value(target: &str) = E0816,
        "`{target}` is a type, not a value",
        hint = "Name a member, such as `{target}::from(x)`, or `{target}::MAX` for an integer type."
    );

    def_error!(
        conversion_argument_count(target: &str, call: &str, found: usize) = E0817,
        "`{target}::{call}` takes one argument, but got {found}",
        label = "{found} arguments given",
        hint = "Write `{target}::{call}(value)` with a single value."
    );

    def_error!(
        conversion_target_unsupported(target: &str, call: &str) = E0818,
        "`{target}::{call}` does not exist: the target is not an integer type",
        hint = "`from`, `clamp` and `exact` convert into an integer type, and `char::from` into a \
                character. For a float target, assign the value or write `as`."
    );

    def_error!(
        conversion_exact_of_float(target: &str, found: &str) = E0819,
        "`{target}::exact` takes an integer, but this argument is a `{found}`",
        label = "a `{found}`, not an integer",
        hint = "A float can carry a fraction that no integer holds. Use `{target}::from(x)`, \
                which answers `null` for it, or round the float first."
    );
}
