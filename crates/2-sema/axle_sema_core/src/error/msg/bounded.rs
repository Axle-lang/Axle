//! Bounded-integer diagnostics — a window that is empty, outside its base type,
//! on a non-integer, written where nothing checks it, violated by a constant
//! stored into it, not proven by a value stored into it, skipped by a cast, or
//! left open to a foreign caller.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        empty_bounded_window(ty: &str) = E0805,
        "The window of `{ty}` is empty, so no value fits it",
        label = "this window is empty",
        hint = "`lo..hi` holds the values from `lo` up to, not including, `hi`, \
                so `hi` must be above `lo`; `lo..=hi` includes `hi` and needs \
                `hi` not below `lo`."
    );

    def_error!(
        bound_outside_base(bound: i128, base: &str, lowest: i128, highest: i128) = E0806,
        "The bound `{bound}` is outside the values of `{base}`, which holds \
         `{lowest}` through `{highest}`",
        label = "outside the range of `{base}`",
        hint = "A window narrows its base type; it cannot reach past it. Use a \
                wider base type, or move the bound inside."
    );

    def_error!(
        bound_not_an_integer_constant(name: &str) = E0806,
        "`{name}` is not an integer constant, so it cannot bound a type",
        hint = "A window's bounds are integer literals (`-3` included) or the \
                names of integer constants declared at the top level."
    );

    def_error!(
        window_on_non_integer(base: &str) = E0807,
        "Only an integer type takes a window, and `{base}` is not one",
        label = "not an integer type",
        hint = "Write the window on `i8` through `i64` or `u8` through `u64`: \
                `i32<0..28>`."
    );

    def_error!(
        constant_outside_window(value: i128, ty: &str) = E0808,
        "The value `{value}` does not fit in `{ty}`",
        hint = "`{ty}` holds only the values inside its bounds. Write one of those, or \
                widen the bounds."
    );

    def_error!(
        value_not_proven_inside_window(ty: &str) = E0820,
        "The value stored here is not proven to be inside `{ty}`",
        hint = "The compiler must be sure before the program runs; it adds no check while \
                it runs. Test the value first with `if (x >= 0 && x < 28) {{ … }}`, return \
                early on the opposite test, or bring it inside with `x.max(0).min(27)`."
    );

    def_error!(
        cast_into_bounded(ty: &str) = E0821,
        "`as {ty}` does not check that the value fits",
        label = "this cast skips the window check",
        hint = "Cast to the plain integer type, test the value with an `if`, then store \
                it: inside the `if`, the compiler knows that it fits."
    );

    def_error!(
        bounded_across_the_foreign_boundary(ty: &str) = E0822,
        "`{ty}` cannot be used on an `extern` function: code outside Axle is not checked",
        hint = "Write the plain integer type in the signature, and check the value inside \
                the function."
    );

    def_error!(
        step_of_bounded_slot(ty: &str) = E0809,
        "This update stores into `{ty}` without a check that the result fits",
        label = "stored without a window check",
        hint = "Write it as an assignment, which is checked: `x = x + 1`. `++`, `--` and \
                `+=` are checked only on a variable or a field, not on an element or a \
                computed target."
    );

    def_error!(
        window_where_nothing_checks_it(ty: &str) = E0809,
        "`{ty}` cannot be used here, because nothing would check the values stored",
        hint = "Bounds are allowed on a parameter, a variable, a field and a return type. \
                In a type argument, an array element, a `ptr<T>` or a function type, write \
                the plain integer type."
    );
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::error::ErrorCode;

    #[test]
    fn test_bounded_diagnostics_carry_their_codes() {
        let span = Span::new(0, 1);
        assert_eq!(
            SemanticError::empty_bounded_window("i32<5..5>", span).code,
            ErrorCode::E0805
        );
        assert_eq!(
            SemanticError::bound_outside_base(300, "u8", 0, 255, span).code,
            ErrorCode::E0806
        );
        assert_eq!(
            SemanticError::bound_not_an_integer_constant("LIMIT", span).code,
            ErrorCode::E0806
        );
        assert_eq!(
            SemanticError::window_on_non_integer("f64", span).code,
            ErrorCode::E0807
        );
        assert_eq!(
            SemanticError::constant_outside_window(30, "i32<0..28>", span).code,
            ErrorCode::E0808
        );
        assert_eq!(
            SemanticError::window_where_nothing_checks_it("i32<0..28>", span).code,
            ErrorCode::E0809
        );
        assert_eq!(
            SemanticError::value_not_proven_inside_window("i32<0..28>", span).code,
            ErrorCode::E0820
        );
        assert_eq!(
            SemanticError::cast_into_bounded("i32<0..28>", span).code,
            ErrorCode::E0821
        );
        assert_eq!(
            SemanticError::bounded_across_the_foreign_boundary("i32<0..28>", span).code,
            ErrorCode::E0822
        );
    }

    #[test]
    fn test_bound_outside_base_names_the_values_the_base_holds() {
        let e = SemanticError::bound_outside_base(300, "u8", 0, 255, Span::new(0, 1));
        assert!(e.message.contains("300") && e.message.contains("255"));
    }
}
