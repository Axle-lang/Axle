//! A relational state that contradicts itself describes no execution, so the
//! dataflow carries it as unreached rather than as facts.
//!
//! The loop exit of `while (t < 5000)` meets the still-climbing ceiling of `t`
//! during the widening delay, which is a negative cycle through κ0. Carried as
//! facts, it pins `nseen - seen.length` far tighter than the settled value at the
//! next loop header; the settled value then reads as a loosening and widens to
//! nothing, and the read loop loses `nseen <= seen.length`.
//!
//! Driven through the real front-end, so the chain (access fact, length floor,
//! header pinning, widening) agrees with actual sema output.

use super::{analyze_code, relational_consume::elided_in};

/// Stores through `nseen` under a constant trip count, then reads up to it.
const CHECKED_STORE: &str = r#"
fn covered(c : i64) : i64 {
    let mut seen : i64[1000] = i64[1000];
    let mut nseen : i64 = 0;
    let mut t : i64 = 0;
    while (t < 5000) {
        if (c == 1) {
            seen[nseen] = 7;
            nseen = nseen + 1;
        }
        t = t + 1;
    }
    let mut z : i64 = 0;
    let mut i : i64 = 0;
    while (i < nseen) {
        z = z + seen[i];
        i = i + 1;
    }
    return z;
}
fn main() : i32 {
    return covered(1) as i32;
}
"#;

/// The same loops with `nseen` stepped without any checked store through it.
const UNRELATED_COUNTER: &str = r#"
fn uncovered(c : i64) : i64 {
    let mut seen : i64[1000] = i64[1000];
    let mut stored : i64 = 0;
    let mut nseen : i64 = 0;
    let mut t : i64 = 0;
    while (t < 5000) {
        if (c == 1) {
            seen[stored] = 7;
            stored = stored + 1;
        }
        if (c == 2) {
            nseen = nseen + 1;
        }
        t = t + 1;
    }
    let mut z : i64 = 0;
    let mut i : i64 = 0;
    while (i < nseen) {
        z = z + seen[i];
        i = i + 1;
    }
    return z;
}
fn main() : i32 {
    return uncovered(1) as i32;
}
"#;

#[test]
fn test_loop_exit_under_a_constant_trip_keeps_the_counter_bound_for_the_read_loop() {
    let covered = elided_in(&analyze_code(CHECKED_STORE).expect("compiles"), "covered");
    let control = elided_in(
        &analyze_code(UNRELATED_COUNTER).expect("compiles"),
        "uncovered",
    );
    assert!(
        covered > control,
        "the checked store shows `nseen < seen.length`, so the read loop's \
         `i < nseen` places `seen[i]` in range ({covered} elided against {control} \
         in the control)"
    );
}

#[test]
fn test_counter_without_a_checked_store_never_elides_the_read() {
    let program = analyze_code(UNRELATED_COUNTER).expect("compiles");
    assert_eq!(
        elided_in(&program, "uncovered"),
        0,
        "nothing relates `nseen` to the array, so no access may be elided"
    );
}
