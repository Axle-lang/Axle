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
use crate::hir_analyses::relational::entry_fact_proves_size_bound;

/// Both call sites pass `v.size()` for the count, so the callee may assume it.
const EVERY_SITE_PROVES: &str = r#"
use std::collections::ArrayList;

fn readAll(v : ArrayList<i64>, n : i32) : i64 {
    let mut total : i64 = 0;
    let mut i : i32 = 0;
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

fn readAll(v : ArrayList<i64>, n : i32) : i64 {
    let mut total : i64 = 0;
    let mut i : i32 = 0;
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

fn readAll(v : ArrayList<i64>, n : i32) : i64 {
    n = 1000;
    let mut total : i64 = 0;
    let mut i : i32 = 0;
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

fn readAll(v : ArrayList<i64>, n : i32) : i64 {
    let mut total : i64 = 0;
    let mut i : i32 = 0;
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

fn proves(source: &str) -> bool {
    let mut program = analyze_code(source).expect("fixture must analyse");
    entry_fact_proves_size_bound(&mut program, "readAll", 1, 0)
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
