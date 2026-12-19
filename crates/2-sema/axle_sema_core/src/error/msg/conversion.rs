//! Diagnostics of the written numeric conversions: `T::from(x)`, `T::clamp(x)`,
//! `T::exact(x)` and the `T::MIN` / `T::MAX` bounds (`E0815`–`E0819`).

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        conversion_source_not_numeric(target: &str, call: &str, found: &str) = E0815,
        "`{target}::{call}` converts a number, found `{found}`",
        hint = "Pass an integer or a float. A character is `c.code`, and a `string` parses through its own functions."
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
        hint = "Name a member: `{target}::from(x)`, or `{target}::MAX` for an integer type"
    );

    def_error!(
        conversion_argument_count(target: &str, call: &str, found: usize) = E0817,
        "`{target}::{call}` takes one argument, found {found}",
        hint = "Write `{target}::{call}(value)`"
    );

    def_error!(
        conversion_target_unsupported(target: &str, call: &str) = E0818,
        "`{target}::{call}` does not exist: the target is not an integer type",
        hint = "`from`, `clamp` and `exact` convert into an integer type, and `char::from` into a \
                character. For a float target, assign the value or write `as`."
    );

    def_error!(
        conversion_exact_of_float(target: &str, found: &str) = E0819,
        "`{target}::exact` takes an integer, found `{found}`",
        hint = "A float has a fraction no integer width holds: use `{target}::from(x)`, which answers \
                `null` for it, or round first"
    );
}
