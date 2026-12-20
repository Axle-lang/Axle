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
        "The value `{value}` is outside the window of `{ty}`",
        hint = "A slot of a bounded type holds only the values of its window. \
                Store a value inside it, or widen the window."
    );

    def_error!(
        value_not_proven_inside_window(ty: &str) = E0820,
        "The value stored here is not proven to be inside `{ty}`",
        hint = "A bounded type is a contract the compiler proves, never one it checks \
                at run time. Prove it with a guard — `if (x >= 0 && x < 28) {{ … }}`, or \
                an early `return` on the opposite test — or bring the value inside \
                first: `x.min(27).max(0)`."
    );

    def_error!(
        cast_into_bounded(ty: &str) = E0821,
        "`as {ty}` would put a value into a bounded type without proving it fits",
        label = "this cast skips the window check",
        hint = "A cast says what a value is, not that it belongs to a window. Cast to \
                the base integer, then prove the window with a guard before storing \
                the value into the bounded slot."
    );

    def_error!(
        bounded_across_the_foreign_boundary(ty: &str) = E0822,
        "`{ty}` is a bounded integer on a function a foreign caller can reach",
        hint = "A caller outside Axle is not checked against the window. Write the \
                base integer on the `extern` signature and prove the window inside \
                Axle, before the value reaches a bounded slot."
    );

    def_error!(
        step_of_bounded_slot(ty: &str) = E0809,
        "This read-modify-write stores into `{ty}`, a bounded integer, with no \
         check of its window",
        label = "stored without a window check",
        hint = "Write the store out so it is checked: `x = x + 1`. `++` / `--` and \
                a compound assignment whose target is not a plain path to a binding \
                or field cannot be held to the window."
    );

    def_error!(
        window_where_nothing_checks_it(ty: &str) = E0809,
        "`{ty}` is a bounded integer, written where no store checks its window",
        hint = "A window is declared on the type of a parameter, a local, a field \
                or a return value. Inside a type argument, an element type, a \
                pointee or a function type, write the base integer instead."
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
