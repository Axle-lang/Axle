//! A loop guard narrows a local the body makes unbounded: the local holds a
//! value of its own type, so `n > 1` leaves it in `[2, MAX]` of that type rather
//! than in nothing. After the loop's join the local's state is wider than its
//! type, and only the type's window closes the guard's `[2, +inf)`.
//!
//! Each fixture starts from a local made unbounded by a product that can wrap
//! its type (the caller's arguments are bounded, the product is not), so the
//! only bound the index can have is the guard's.

use axle_hir::BoundsCheckPolicy;

use super::analyze_code;
use super::method_return_summary::index_guards;

/// The Collatz step: `n` goes unbounded through `3 * n + 1`, and the loop guard
/// `n > 1` is the only fact left about it, enough to make `n % 2` non-negative.
const COLLATZ_PARITY: &str = r#"
fn probe(start : i64) : i32 {
    let mut table : i32[2] = i32[2];
    let mut n : i64 = start * 9223372036854775807;
    let mut seen : i32 = 0;
    while (n > 1) {
        seen = seen + table[(n % 2) as i32];
        if (n % 2 == 0) {
            n = n / 2;
        } else {
            n = 3 * n + 1;
        }
    }
    return seen;
}

fn main() : i32 {
    let mut s : i32 = 0;
    for (j of 0..5) {
        s = s + probe(j as i64);
    }
    return s;
}
"#;

#[test]
fn test_loop_guard_bounds_a_local_its_body_makes_unbounded() {
    let program = analyze_code(COLLATZ_PARITY).expect("the fixture compiles");
    assert_eq!(
        index_guards(&program, "probe"),
        vec![BoundsCheckPolicy::Elided],
        "n > 1 leaves n in [2, MAX], so n % 2 is in [0, 1]"
    );
}

/// The control: no guard, the same unbounded local keeps its check.
const UNGUARDED_UNBOUNDED_INDEX: &str = r#"
fn probe(k : i32) : i32 {
    let mut table : i32[10] = i32[10];
    let i : i32 = k * 2147483647;
    return table[i];
}

fn main() : i32 {
    let mut s : i32 = 0;
    for (j of 0..5) {
        s = s + probe(j);
    }
    return s;
}
"#;

#[test]
fn test_unguarded_unbounded_local_keeps_its_check() {
    let program = analyze_code(UNGUARDED_UNBOUNDED_INDEX).expect("the fixture compiles");
    assert_eq!(
        index_guards(&program, "probe"),
        vec![BoundsCheckPolicy::Checked]
    );
}
