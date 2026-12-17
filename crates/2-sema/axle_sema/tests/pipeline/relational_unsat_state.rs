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

use axle_hir::program::HirProgram;

use axle_sema::Transform;

use super::analyze_code_without_transforms;
use super::relational_consume::elided_in;

/// The program with its loops left scalar: the vectoriser's remainder is
/// covered by the guard it restates, which would count on both sides of the
/// comparison and hide what the relational state proves.
fn scalar(source: &str) -> HirProgram {
    analyze_code_without_transforms(source, &[Transform::AutoVectorize]).expect("compiles")
}

/// Stores through `nseen` under a constant trip count, then reads up to it.
const CHECKED_STORE: &str = r#"
fn covered(c : i64) : i64 {
    var seen : i64[1000] = i64[1000];
    var nseen : i64 = 0;
    var t : i64 = 0;
    while (t < 5000) {
        if (c == 1) {
            seen[nseen] = 7;
            nseen = nseen + 1;
        }
        t = t + 1;
    }
    var z : i64 = 0;
    var i : i64 = 0;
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
    var seen : i64[1000] = i64[1000];
    var stored : i64 = 0;
    var nseen : i64 = 0;
    var t : i64 = 0;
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
    var z : i64 = 0;
    var i : i64 = 0;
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
    let covered = elided_in(&scalar(CHECKED_STORE), "covered");
    let control = elided_in(&scalar(UNRELATED_COUNTER), "uncovered");
    assert!(
        covered > control,
        "the checked store shows `nseen < seen.length`, so the read loop's \
         `i < nseen` places `seen[i]` in range ({covered} elided against {control} \
         in the control)"
    );
}

#[test]
fn test_counter_without_a_checked_store_never_elides_the_read() {
    let program = scalar(UNRELATED_COUNTER);
    assert_eq!(
        elided_in(&program, "uncovered"),
        0,
        "nothing relates `nseen` to the array, so no access may be elided"
    );
}
