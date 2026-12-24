//! What a `drop` statement may name, asserted on the diagnostic itself.
//!
//! The matching `compile_fail` samples hold only the error code, and the two
//! `E0001` refusals share it with every other generic rejection — so the
//! message is what proves each sample fails for the reason it states.

use super::analyze_code;

const CELL: &str = "class Cell {
        pub buf : i32[];
        Cell() { self.buf = new i32[2]; }
    }";

#[test]
fn test_drop_of_a_static_array_is_refused_as_not_releasable() {
    let errors =
        analyze_code("fn main() : i32 { var a : i32[4] = [0, 0, 0, 0]; drop a; return 0; }")
            .expect_err("an inline array has no allocation to release");
    assert!(
        errors
            .iter()
            .any(|e| e.message.contains("`drop` needs an owned object")),
        "{errors:?}"
    );
}

#[test]
fn test_drop_of_a_nullable_value_is_refused_with_the_null_assignment_as_the_way() {
    let errors =
        analyze_code("fn main() : i32 { var a : i32[] | null = new i32[2]; drop a; return 0; }")
            .expect_err("a nullable value is released by assigning null");
    assert!(
        errors
            .iter()
            .any(|e| e.message.contains("`drop` cannot release a `i32[] | null`")),
        "{errors:?}"
    );
}

#[test]
fn test_drop_of_a_field_of_a_shared_value_is_refused() {
    let source = format!(
        "{CELL}
         fn release(h : Shared<Cell>) : void {{ drop h.buf; }}"
    );
    let errors = analyze_code(&source).expect_err("the block releases its own fields");
    assert!(
        errors.iter().any(|e| e
            .message
            .contains("cannot release a field of an object held by a `Shared<T>`")),
        "{errors:?}"
    );
}

#[test]
fn test_drop_of_an_owned_object_field_is_accepted() {
    let source = format!(
        "{CELL}
         fn main() : i32 {{
             var h : Cell = new Cell();
             drop h.buf;
             return 0;
         }}"
    );
    analyze_code(&source).expect("a field of an object the caller owns may be released");
}
