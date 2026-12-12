//! Integer literals and folded constants against the slot that receives them:
//! which values a declared width refuses, on real source through the front end.

use super::analyze_code_recovering;
use crate::error::ErrorCode;

/// The error codes a program sema refuses carries, in the order they were raised.
fn refused_with(source: &str) -> Vec<ErrorCode> {
    analyze_code_recovering(source)
        .1
        .iter()
        .map(|e| e.code)
        .collect()
}

/// The magnitude of `i32::MIN` alone is one past `i32::MAX`, so a bare literal
/// refuses it at an `i32` slot.
#[test]
fn test_literal_2147483648_at_an_i32_slot_is_refused_e0001() {
    assert!(
        refused_with("fn main() : void { let x : i32 = 2147483648; }").contains(&ErrorCode::E0001)
    );
}

/// The negation folds before the magnitude is range-checked, so `i32::MIN` is
/// writable. The refusal above is what proves the range check runs at all.
#[test]
fn test_literal_minus_2147483648_at_an_i32_slot_is_accepted() {
    let codes = refused_with("fn main() : void { let x : i32 = -2147483648; }");
    assert!(
        !codes.contains(&ErrorCode::E0001),
        "the smallest i32 is writable: {codes:?}"
    );
}

#[test]
fn test_literal_minus_2147483649_at_an_i32_slot_is_refused_e0001() {
    assert!(
        refused_with("fn main() : void { let x : i32 = -2147483649; }").contains(&ErrorCode::E0001)
    );
}

/// The fold of `i32::MAX + 1` is the value the slot cannot hold, so the
/// top-level range check refuses it.
#[test]
fn test_i32_sum_past_max_is_refused_by_the_fold_e0001() {
    assert!(
        refused_with("fn main() : void { let x : i32 = 2147483647 + 1; }")
            .contains(&ErrorCode::E0001)
    );
}

#[test]
fn test_hex_literal_0x100_at_a_u8_slot_is_refused_e0001() {
    assert!(refused_with("fn main() : void { let x : u8 = 0x100; }").contains(&ErrorCode::E0001));
}

#[test]
fn test_hex_literal_0xff_at_a_u8_slot_is_accepted() {
    let codes = refused_with("fn main() : void { let x : u8 = 0xFF; }");
    assert!(!codes.contains(&ErrorCode::E0001), "{codes:?}");
}

#[test]
fn test_binary_literal_256_at_a_u8_slot_is_refused_e0001() {
    assert!(
        refused_with("fn main() : void { let x : u8 = 0b100000000; }").contains(&ErrorCode::E0001)
    );
}

/// Digit separators are stripped before the value is read, so `1_000` is the
/// number `1000`, which an `i8` slot refuses.
#[test]
fn test_underscored_literal_1000_at_an_i8_slot_is_refused_e0001() {
    assert!(refused_with("fn main() : void { let x : i8 = 1_000; }").contains(&ErrorCode::E0001));
}

#[test]
fn test_underscored_literal_1000000_at_an_i32_slot_is_accepted() {
    let codes = refused_with("fn main() : void { let x : i32 = 1_000_000; }");
    assert!(!codes.contains(&ErrorCode::E0001), "{codes:?}");
}

/// `0 - 1` folds to `-1`, which an unsigned slot cannot hold.
#[test]
fn test_unsigned_difference_below_zero_is_refused_e0001() {
    assert!(refused_with("fn main() : void { let x : u8 = 0 - 1; }").contains(&ErrorCode::E0001));
}

#[test]
fn test_i64_max_plus_one_is_refused_e0001() {
    assert!(
        refused_with("fn main() : void { let x : i64 = 9223372036854775807 + 1; }")
            .contains(&ErrorCode::E0001)
    );
}

/// Division and modulo by a literal zero are both refused before codegen sees
/// the trap.
#[test]
fn test_modulo_by_literal_zero_is_refused_e0019() {
    assert!(refused_with("fn main() : void { let x : i32 = 5 % 0; }").contains(&ErrorCode::E0019));
}
