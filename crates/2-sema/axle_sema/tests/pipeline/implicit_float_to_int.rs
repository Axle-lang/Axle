//! A float flowing into an integer slot reads the same wherever the slot is.
//!
//! The matching `compile_fail` samples hold only the error code, which every
//! generic type mismatch shares; the message is what proves each form reaches
//! the dedicated refusal that names the rounding and the `as` conversion.

use super::analyze_code;

const DEDICATED_TEXT: &str = "an implicit float-to-int conversion is lossy";

/// Every form that fits a value to an integer slot, each written with a float.
const FORMS: [(&str, &str); 5] = [
    ("let", "fn main() : i32 { let n : i32 = 1.5; return n; }"),
    (
        "assignment",
        "fn main() : i32 { var n : i32 = 0; n = 1.5; return n; }",
    ),
    (
        "compound assignment",
        "fn main() : i32 { var n : i32 = 0; n += 1.5; return n; }",
    ),
    (
        "call argument",
        "fn take(n : i32) : i32 { return n; } fn main() : i32 { return take(1.5); }",
    ),
    ("return", "fn main() : i32 { return 1.5; }"),
];

#[test]
fn test_float_into_an_integer_slot_gets_the_dedicated_text_in_every_form() {
    for (form, source) in FORMS {
        let errors = analyze_code(source)
            .expect_err(&format!("a float cannot flow into an integer slot: {form}"));
        assert!(
            errors.iter().any(|e| e.message.contains(DEDICATED_TEXT)),
            "{form}: expected the dedicated float-to-int text, got {errors:?}"
        );
    }
}

#[test]
fn test_integer_into_an_integer_slot_of_another_width_keeps_the_generic_text() {
    let errors =
        analyze_code("fn main() : i32 { let wide : i64 = 1; let n : i32 = wide; return n; }")
            .expect_err("narrowing an integer is refused, but it is not a float conversion");
    assert!(
        errors.iter().all(|e| !e.message.contains(DEDICATED_TEXT)),
        "{errors:?}"
    );
}
