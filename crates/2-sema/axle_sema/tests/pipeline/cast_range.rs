//! What an integer cast does to a value's range, end to end: a bit-preserving
//! cast keeps a mask's bound and drops the guard it feeds, while a widening
//! that sign-extends a negative into an unsigned type does not keep the old
//! interval.
//!
//! The refusal is paired with an acceptance over a near-identical program, so a
//! rule that proves nothing turns the acceptance red and a rule that proves too
//! much turns the refusal red.

use axle_hir_core::verdict::BoundsCheckPolicy;

use super::analyze_code;
use super::method_return_summary::index_guards;

/// A mask read back as a signed index into a table the mask fits.
const MASKED_REINTERPRET: &str = r#"
fn probe(x : u32) : i32 {
    var table : i32[16] = i32[16];
    let slot : i32 = (x & 15) as i32;
    return table[slot];
}

fn main() : i32 {
    return probe(7);
}
"#;

#[test]
fn test_cast_same_width_reinterpret_of_a_mask_drops_the_guard() {
    let program = analyze_code(MASKED_REINTERPRET).expect("the fixture compiles");
    assert_eq!(
        index_guards(&program, "probe"),
        vec![BoundsCheckPolicy::Elided],
        "(x & 15) is in [0, 15] as a u32 and as the i32 it is reinterpreted to"
    );
}

/// A negative `i32` sign-extended to `u64` and divided down: its true value is
/// 4, one past the table, while the unchanged negative interval would divide to
/// 0.
const NEGATIVE_WIDENED_TO_UNSIGNED: &str = r#"
fn probe(x : u32) : i32 {
    var table : i32[4] = i32[4];
    let negative : i32 = ((x & 7) as i32) - 8;
    let slot : u64 = (negative as u64) / 4000000000000000000;
    return table[slot as i32];
}

fn main() : i32 {
    return probe(7);
}
"#;

#[test]
fn test_cast_signed_to_unsigned_widening_of_a_negative_keeps_the_guard() {
    let program = analyze_code(NEGATIVE_WIDENED_TO_UNSIGNED).expect("the fixture compiles");
    assert_eq!(
        index_guards(&program, "probe"),
        vec![BoundsCheckPolicy::Checked],
        "-8 as u64 is 2^64 - 8, so the quotient is 4 and the table has 4 cells"
    );
}
