//! A buffer a function returns fresh, also through recursion, is handed to the
//! caller: the callee releases nothing it returned.
//!
//! The recursive case reaches its fresh return through a self-call, so the
//! verdict has to hold through the call graph's fixpoint, not on one body.

use crate::tests::array_releases_in;

const REC: &str = "fn rec(n : i64) : i64[] {
    if (n == 0) { return new i64[1]; }
    return rec(n - 1);
}
";

#[test]
fn test_recursive_fresh_return_is_not_released_by_the_recursive_callee() {
    let pinned_local = "fn plain(n : i64) : i64 {
    var a : i64[] = new i64[n];
    let p : i64[] = a;
    return p[0];
}
";
    let body = format!("{REC}{pinned_local}");
    assert_eq!(array_releases_in("rec", &body), 0);
    assert_eq!(array_releases_in("plain", &body), 1);
}

/// A parameter the callee takes `own` is handed back by `return`, so the caller
/// owns the buffer and the callee releases nothing.
#[test]
fn test_own_parameter_returned_is_handed_to_the_caller_not_released_by_the_callee() {
    let body = "fn echo(own b : i64[]) : i64[] { return b; }
fn useEcho(n : i64) : i64 { let a : i64[] = echo(new i64[n]); return a[0]; }
";
    assert_eq!(array_releases_in("echo", body), 0);
    assert_eq!(array_releases_in("useEcho", body), 1);
}
