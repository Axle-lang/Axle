//! The interprocedural **entry facts** — what a function may assume about its
//! parameters because every caller guarantees it — driven through the real
//! front-end, not a hand-built HIR.
//!
//! The fact under test is `size <= recv.size()`: a callee taking a container and
//! a count may assume the count is within the container, *if* every call site
//! establishes it. That assumption is what lets its internal `recv.get(i)` under
//! `i < size` retarget to an unchecked access — so a wrongly-granted fact is a
//! silent out-of-bounds read, and every test below that asserts a fact is
//! **dropped** is an anti-OOB tripwire, not a missed-optimisation check.

use super::analyze_code;
use crate::hir_analyses::relational::{
    call_in_proves_receiver_non_empty, entry_fact_proves_size_bound,
};

/// Both call sites pass `v.size()` for the count, so the callee may assume it.
const EVERY_SITE_PROVES: &str = r#"
use std::collections::ArrayList;

fn readAll(v : ArrayList<i64>, n : i64) : i64 {
    let mut total : i64 = 0;
    let mut i : i64 = 0;
    while (i < n) {
        total = total + (v.get(i) ?? 0);
        i = i + 1;
    }
    return total;
}

fn main() : i32 {
    let mut a : ArrayList<i64> = new ArrayList<i64>();
    a.add(1);
    let mut b : ArrayList<i64> = new ArrayList<i64>();
    b.add(2);
    b.add(3);
    return (readAll(a, a.size()) + readAll(b, b.size())) as i32;
}
"#;

/// One site passes an unrelated literal — the meet over sites must empty the
/// fact, because that caller can violate it.
const ONE_SITE_PASSES_A_LITERAL: &str = r#"
use std::collections::ArrayList;

fn readAll(v : ArrayList<i64>, n : i64) : i64 {
    let mut total : i64 = 0;
    let mut i : i64 = 0;
    while (i < n) {
        total = total + (v.get(i) ?? 0);
        i = i + 1;
    }
    return total;
}

fn main() : i32 {
    let mut a : ArrayList<i64> = new ArrayList<i64>();
    a.add(1);
    return (readAll(a, a.size()) + readAll(a, 1000)) as i32;
}
"#;

/// Every site proves it, but the body **reassigns** the count parameter — so the
/// entry value is not the value the loop runs against, and nothing stated about
/// that parameter survives.
const BODY_REASSIGNS_THE_COUNT: &str = r#"
use std::collections::ArrayList;

fn readAll(v : ArrayList<i64>, n : i64) : i64 {
    n = 1000;
    let mut total : i64 = 0;
    let mut i : i64 = 0;
    while (i < n) {
        total = total + (v.get(i) ?? 0);
        i = i + 1;
    }
    return total;
}

fn main() : i32 {
    let mut a : ArrayList<i64> = new ArrayList<i64>();
    a.add(1);
    return readAll(a, a.size()) as i32;
}
"#;

/// Every site proves it, but the body **shrinks** the container — so
/// `recv.size()` can fall below the fixed entry count on a later iteration.
const BODY_SHRINKS_THE_CONTAINER: &str = r#"
use std::collections::ArrayList;

fn readAll(mut v : ArrayList<i64>, n : i64) : i64 {
    let mut total : i64 = 0;
    let mut i : i64 = 0;
    while (i < n) {
        total = total + (v.get(i) ?? 0);
        v.clear();
        i = i + 1;
    }
    return total;
}

fn main() : i32 {
    let mut a : ArrayList<i64> = new ArrayList<i64>();
    a.add(1);
    return readAll(a, a.size()) as i32;
}
"#;

/// The sole call site follows an `add`, so it proves the container is non-empty
/// and the callee's read of slot zero stands on a strict entry bound.
///
/// The accessor's result is bound to a local before the `??`: `accessor_coalesce`
/// opens a `??` written directly over a bounded read and erases the call, and the
/// probe below reads the entry fact off that call node.
const SITE_FOLLOWS_AN_ADD: &str = r#"
use std::collections::ArrayList;

fn headSum(h : ArrayList<i64>, n : i64) : i64 {
    let mut total : i64 = 0;
    let mut i : i64 = 0;
    while (i < n) {
        let g : i64 | null = h.get(0);
        total = total + (g ?? 0);
        i = i + 1;
    }
    return total;
}

fn main() : i32 {
    let v : ArrayList<i64> = new ArrayList<i64>();
    v.add(7);
    return headSum(v, 3) as i32;
}
"#;

/// The same callee, called on a container nothing was added to: the site proves
/// only that the size is non-negative. Bound to a local for the reason
/// [`SITE_FOLLOWS_AN_ADD`] gives.
const SITE_ON_AN_EMPTY_CONTAINER: &str = r#"
use std::collections::ArrayList;

fn headSum(h : ArrayList<i64>, n : i64) : i64 {
    let mut total : i64 = 0;
    let mut i : i64 = 0;
    while (i < n) {
        let g : i64 | null = h.get(0);
        total = total + (g ?? 0);
        i = i + 1;
    }
    return total;
}

fn main() : i32 {
    let v : ArrayList<i64> = new ArrayList<i64>();
    return headSum(v, 3) as i32;
}
"#;

fn proves(source: &str) -> bool {
    let mut program = analyze_code(source).expect("fixture must analyse");
    entry_fact_proves_size_bound(&mut program, "readAll", 1, 0)
}

fn reads_slot_zero_of_a_non_empty_container(source: &str) -> bool {
    let mut program = analyze_code(source).expect("fixture must analyse");
    call_in_proves_receiver_non_empty(&mut program, "headSum")
}

#[test]
fn test_strict_entry_bound_reaches_the_states_the_consumers_read() {
    // The sole site proves `0 - size(h) <= -1`. That bound is a free fact, not a
    // candidate, and must be seeded in the solve the consumers read even though no
    // candidate verifies; seeded only inside the verification rounds, the callee
    // reads the non-strict `<= 0` and its read of slot zero keeps the null path.
    assert!(
        reads_slot_zero_of_a_non_empty_container(SITE_FOLLOWS_AN_ADD),
        "a site that follows an add must leave the callee a strict size floor"
    );
}

#[test]
fn test_strict_entry_bound_absent_when_the_site_may_pass_an_empty_container() {
    // The anti-OOB half: with nothing added, a strict floor would elide the
    // null path of a read that really does run on an empty container.
    assert!(
        !reads_slot_zero_of_a_non_empty_container(SITE_ON_AN_EMPTY_CONTAINER),
        "an empty container must not be reported non-empty"
    );
}

#[test]
fn test_entry_fact_granted_when_every_call_site_establishes_it() {
    assert!(
        proves(EVERY_SITE_PROVES),
        "both sites pass `v.size()` — the callee may assume `n <= v.size()`"
    );
}

#[test]
fn test_entry_fact_dropped_when_one_call_site_passes_a_violating_argument() {
    // The tripwire: `readAll(a, 1000)` on a 1-element list. Granting the fact
    // here retargets the loop's `v.get(i)` to an unchecked read and walks off
    // the end. The meet over sites is what stops it — one site proving nothing
    // contributes ⊤ and empties the result.
    assert!(
        !proves(ONE_SITE_PASSES_A_LITERAL),
        "a single violating call site must drop the fact for every caller"
    );
}

#[test]
fn test_entry_fact_dropped_when_the_body_reassigns_the_parameter() {
    // `n = 1000` means the loop runs against a value no call site ever
    // guaranteed. The gate forgets the whole parameter group, so no relation
    // stated about `n` survives — not merely the size one.
    assert!(
        !proves(BODY_REASSIGNS_THE_COUNT),
        "a reassigned parameter no longer holds its entry value"
    );
}

#[test]
fn test_entry_fact_dropped_when_the_body_can_shrink_the_container() {
    // The loop header re-checks `i < n` against the **fixed** entry `n`, never a
    // live `v.size()`. A `clear()` inside the body drops the size below `n`, so
    // a later iteration reads past the end.
    assert!(
        !proves(BODY_SHRINKS_THE_CONTAINER),
        "a container the body shrinks invalidates any bound against its size"
    );
}
