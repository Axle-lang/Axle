//! A buffer a callee returns fresh is owned by the caller, which releases it once
//! at its own exit, and the callee itself releases nothing it handed over.
//!
//! The cases differ in how the callee reaches its `return` (straight line, one
//! branch) and in how many calls the caller makes, so a release count that drifts
//! names the shape that lost its owner.

use crate::tests::array_releases_in;

const MAKE: &str = "fn make(n : i64) : i64[] { return new i64[n]; }\n";

#[test]
fn test_fresh_return_bound_by_the_caller_is_released_once_by_the_caller() {
    let body =
        format!("{MAKE}fn useMake(n : i64) : i64 {{ let a : i64[] = make(n); return a[0]; }}\n");
    assert_eq!(array_releases_in("useMake", &body), 1);
}

#[test]
fn test_fresh_return_is_not_released_by_the_callee_that_returns_it() {
    let pinned_local = "fn plain(n : i64) : i64 {
    var a : i64[] = new i64[n];
    let p : i64[] = a;
    return p[0];
}
";
    let body = format!("{MAKE}{pinned_local}");
    assert_eq!(array_releases_in("make", MAKE), 0);
    assert_eq!(array_releases_in("plain", &body), 1);
}

/// Two fresh results bound to two names are two owners.
#[test]
fn test_fresh_returns_bound_to_two_names_are_released_twice() {
    let body = format!(
        "{MAKE}fn two(n : i64) : i64 {{ let a : i64[] = make(n); let b : i64[] = make(n + 1); return a[0] + b[0]; }}\n"
    );
    assert_eq!(array_releases_in("two", &body), 2);
}

/// A callee with two returns, each fresh, still hands its caller one owner.
#[test]
fn test_fresh_return_from_either_branch_is_released_once_by_the_caller() {
    let body = "fn pick(n : i64, c : bool) : i64[] {
    if (c) { return new i64[n]; }
    return new i64[1];
}
fn usePick(n : i64, c : bool) : i64 {
    let a : i64[] = pick(n, c);
    return a[0];
}
";
    assert_eq!(array_releases_in("usePick", body), 1);
}

/// A fresh result the caller never names still reaches its exit as an owner.
#[test]
fn test_fresh_return_discarded_by_the_caller_is_released_by_the_caller() {
    let body =
        format!("{MAKE}fn discard(n : i64) : i64 {{ let a : i64[] = make(n); return 0; }}\n");
    assert_eq!(array_releases_in("discard", &body), 1);
}
