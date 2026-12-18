//! A loop guard narrows a local the body makes unbounded: the local holds a
//! value of its own type, so `n > 1` leaves it in `[2, MAX]` of that type rather
//! than in nothing. After the loop's join the local's state is wider than its
//! type, and only the type's window closes the guard's `[2, +inf)`.
//!
//! Each fixture starts from a local made unbounded by a product that can wrap
//! its type (the caller's arguments are bounded, the product is not), so the
//! only bound the index can have is the guard's.

use axle_hir_core::verdict::BoundsCheckPolicy;

use super::analyze_code;
use super::method_return_summary::index_guards;

/// The Collatz step: `n` goes unbounded through `3 * n + 1`, and the loop guard
/// `n > 1` is the only fact left about it, enough to make `n % 2` non-negative.
const COLLATZ_PARITY: &str = r#"
fn probe(start : i64) : i32 {
    var table : i32[2] = i32[2];
    var n : i64 = start * 9223372036854775807;
    var seen : i32 = 0;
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
    var s : i32 = 0;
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
    var table : i32[10] = i32[10];
    let i : i32 = k * 2147483647;
    return table[i];
}

fn main() : i32 {
    var s : i32 = 0;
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

/// A guard on a shifted local reaches a callee through the argument: the call
/// passes `x - n`, `n` a bounded local, under `x - n >= 0`, so the callee's
/// parameter is non-negative at its only call site.
const SHIFTED_GUARD_ARGUMENT: &str = r#"
fn get(table : i32[], i : i32) : i32 {
    return table[i];
}

fn main() : i32 {
    var table : i32[] = new i32[130];
    var total : i32 = 0;
    for (x of 0..128) {
        let n : i32 = 3;
        if (x - n >= 0) {
            total = total + get(table, x - n);
        }
    }
    return total & 1;
}
"#;

#[test]
fn test_shifted_guard_bounds_an_argument_the_callee_indexes_with() {
    let program = analyze_code(SHIFTED_GUARD_ARGUMENT).expect("the fixture compiles");
    assert_eq!(
        index_guards(&program, "get"),
        vec![BoundsCheckPolicy::Elided],
        "x - n >= 0 over a wrap-free subtraction leaves x - n in [0, 124]"
    );
}

/// The control: with no guard the argument can be negative, so the callee keeps
/// its check.
const UNGUARDED_SHIFTED_ARGUMENT: &str = r#"
fn get(table : i32[], i : i32) : i32 {
    return table[i];
}

fn main() : i32 {
    var table : i32[] = new i32[130];
    var total : i32 = 0;
    for (x of 0..128) {
        let n : i32 = 3;
        total = total + get(table, x - n);
    }
    return total & 1;
}
"#;

#[test]
fn test_unguarded_shifted_argument_keeps_the_callee_check() {
    let program = analyze_code(UNGUARDED_SHIFTED_ARGUMENT).expect("the fixture compiles");
    assert_eq!(
        index_guards(&program, "get"),
        vec![BoundsCheckPolicy::Checked],
        "x - 3 is negative for x < 3"
    );
}

/// The guard is on the expression, so it holds whatever interval `n` has: `n` is
/// a loop counter here, and `x - n` is proven non-negative for the call even
/// though neither `x` nor `n` alone says so.
const GUARD_ON_A_DIFFERENCE_OF_RANGES: &str = r#"
fn get(table : i32[], i : i32) : i32 {
    return table[i];
}

fn main() : i32 {
    var table : i32[] = new i32[130];
    var total : i32 = 0;
    for (x of 0..128) {
        var g : i32 = 0;
        while (g < 4) {
            let n : i32 = g + 1;
            if (x - n >= 0) {
                total = total + get(table, x - n);
            }
            g = n;
        }
    }
    return total & 1;
}
"#;

#[test]
fn test_guard_on_a_difference_of_two_ranges_proves_the_expression() {
    let program = analyze_code(GUARD_ON_A_DIFFERENCE_OF_RANGES).expect("the fixture compiles");
    assert_eq!(
        index_guards(&program, "get"),
        vec![BoundsCheckPolicy::Elided],
        "x - n >= 0 is a fact about x - n itself"
    );
}

/// The control: a store to an operand between the guard and the call makes the
/// fact stale, so the argument is not proven and the callee keeps its check.
const OPERAND_WRITTEN_AFTER_THE_GUARD: &str = r#"
fn get(table : i32[], i : i32) : i32 {
    return table[i];
}

fn main() : i32 {
    var table : i32[] = new i32[130];
    var total : i32 = 0;
    for (x of 0..128) {
        var n : i32 = 1;
        if (x - n >= 0) {
            n = n + 100;
            total = total + get(table, x - n);
        }
    }
    return total & 1;
}
"#;

#[test]
fn test_write_to_an_operand_after_the_guard_drops_the_expression_fact() {
    let program = analyze_code(OPERAND_WRITTEN_AFTER_THE_GUARD).expect("the fixture compiles");
    assert_eq!(
        index_guards(&program, "get"),
        vec![BoundsCheckPolicy::Checked],
        "n changed after the guard, so x - n >= 0 no longer speaks of the argument"
    );
}

/// The call sits inside the guard chain: `b` of `a && b` runs only when `a`
/// held, so the call's argument is proven by the conjuncts to its left.
const CALL_INSIDE_THE_GUARD_CHAIN: &str = r#"
fn get(table : i32[], i : i32) : i32 {
    return table[i];
}

fn main() : i32 {
    var table : i32[] = new i32[130];
    var total : i32 = 0;
    for (x of 0..128) {
        var g : i32 = 0;
        while (g < 4) {
            let n : i32 = g + 1;
            if (x - n >= 0 && get(table, x - n) == 0) {
                total = total + 1;
            }
            g = n;
        }
    }
    return total & 1;
}
"#;

#[test]
fn test_call_inside_a_conjunction_sees_the_guard_to_its_left() {
    let program = analyze_code(CALL_INSIDE_THE_GUARD_CHAIN).expect("the fixture compiles");
    assert_eq!(
        index_guards(&program, "get"),
        vec![BoundsCheckPolicy::Elided],
        "the right operand of && runs only when the guard held"
    );
}

/// The control: the same call on the left of the guard runs unguarded.
const CALL_BEFORE_THE_GUARD: &str = r#"
fn get(table : i32[], i : i32) : i32 {
    return table[i];
}

fn main() : i32 {
    var table : i32[] = new i32[130];
    var total : i32 = 0;
    for (x of 0..128) {
        var g : i32 = 0;
        while (g < 4) {
            let n : i32 = g + 1;
            if (get(table, x - n) == 0 && x - n >= 0) {
                total = total + 1;
            }
            g = n;
        }
    }
    return total & 1;
}
"#;

#[test]
fn test_call_before_the_guard_in_a_conjunction_keeps_the_check() {
    let program = analyze_code(CALL_BEFORE_THE_GUARD).expect("the fixture compiles");
    assert_eq!(
        index_guards(&program, "get"),
        vec![BoundsCheckPolicy::Checked],
        "the call runs before the guard is known"
    );
}

/// The guard holds before the `try`, but the block may have written an operand
/// before it threw, so the handler cannot rely on what the guard proved about
/// the difference.
const OPERAND_WRITTEN_IN_THE_TRY_BLOCK: &str = r#"
exception Oops {
    constructor(message : string) {
        super(message);
    }
}

fn get(table : i32[], i : i32) : i32 {
    return table[i];
}

fn main() : i32 {
    var table : i32[] = new i32[130];
    var total : i32 = 0;
    for (x of 0..128) {
        var g : i32 = 0;
        while (g < 4) {
            let n : i32 = g + 1;
            var base : i32 = x;
            if (base - n >= 0) {
                try {
                    base = base - 100;
                    total = total + 1;
                } catch e : Oops {
                    total = total + get(table, base - n);
                }
            }
            g = n;
        }
    }
    return total & 1;
}
"#;

#[test]
fn test_write_in_the_try_block_drops_the_expression_fact_for_the_handler() {
    let program = analyze_code(OPERAND_WRITTEN_IN_THE_TRY_BLOCK).expect("the fixture compiles");
    assert_eq!(
        index_guards(&program, "get"),
        vec![BoundsCheckPolicy::Checked],
        "the try block may have changed base before the handler ran"
    );
}
