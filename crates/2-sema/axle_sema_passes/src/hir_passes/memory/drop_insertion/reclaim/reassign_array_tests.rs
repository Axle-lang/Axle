//! A store that gives a local array a new buffer releases the buffer it displaces,
//! and the local's own exit releases the buffer it holds last.
//!
//! Each program pairs a reassignment with its scope end, so a count that drifts
//! names the store or the exit that changed.

use crate::tests::array_releases_in;

/// The first buffer is displaced by the store and released there; the second is
/// released at the end of the scope.
#[test]
fn test_array_reassigned_once_releases_the_displaced_buffer_and_its_own() {
    let body = "fn once(n : i64) : i64 {
    var a : i64[] = new i64[n];
    a = new i64[n + 1];
    return a[0];
}
";
    assert_eq!(array_releases_in("once", body), 2);
}

/// A store in a loop displaces one buffer per turn, but is one statement, so the
/// loop adds one release and the scope end adds the last.
#[test]
fn test_array_reassigned_in_a_loop_has_one_release_site_and_one_at_scope_end() {
    let body = "fn turns(n : i64) : i64 {
    var a : i64[] = new i64[n];
    var i : i64 = 0;
    while (i < n) {
        a = new i64[n];
        i = i + 1;
    }
    return a[0];
}
";
    assert_eq!(array_releases_in("turns", body), 2);
}

/// A buffer that is returned after the reassignment is the caller's, so only the
/// displaced one is released here.
#[test]
fn test_array_reassigned_then_returned_releases_only_the_displaced_buffer() {
    let body = "fn giveNew(n : i64) : i64[] {
    var a : i64[] = new i64[n];
    a = new i64[n + 1];
    return a;
}
";
    assert_eq!(array_releases_in("giveNew", body), 1);
}

/// An array never reassigned is released once, at its scope end.
#[test]
fn test_array_never_reassigned_is_released_once_at_scope_end() {
    let body = "fn steady(n : i64) : i64 {
    var a : i64[] = new i64[n];
    let pinned : i64[] = a;
    a[0] = n;
    return a[0];
}
";
    assert_eq!(array_releases_in("steady", body), 1);
}
