//! A store between two local arrays moves the buffer along, and a store from a
//! call displaces the buffer the target held. Each case pairs the store with the
//! scope end, so the count names the release that moved or was displaced.

use crate::tests;

const MAKE: &str = "fn make(n : i64) : i64[] { return new i64[n]; }\n";
/// The array releases of `function`, in a program made of `body` and what it calls.
fn array_releases_in(function: &str, body: &str) -> usize {
    tests::array_releases_in(function, &format!("{MAKE}{body}"))
}

/// `b = a` moves a's buffer onto `b`: the buffer `b` held is displaced and
/// released there, and the moved buffer is released once, by `b` at the scope end.
#[test]
fn test_store_moves_the_buffer_and_releases_the_one_it_displaces_once() {
    let body = "fn moved(n : i64) : i64 {
    var a : i64[] = new i64[n];
    var b : i64[] = new i64[n];
    b = a;
    return b[0];
}
";
    assert_eq!(array_releases_in("moved", body), 2);
}

/// Swapping two owners through a temp permutes them: no buffer is displaced, and
/// each owner is released once at the scope end.
#[test]
fn test_swap_through_a_temp_releases_each_owner_once_at_the_scope_end() {
    let body = "fn swap(n : i64) : i64 {
    var a : i64[] = new i64[n];
    var b : i64[] = new i64[n];
    let t : i64[] = a;
    a = b;
    b = t;
    return a[0] + b[0];
}
";
    assert_eq!(array_releases_in("swap", body), 2);
}

/// A call's fresh result stored over a local displaces that local's buffer, and
/// both locals are released at the scope end: three releases in all.
#[test]
fn test_store_from_a_fresh_call_result_displaces_the_old_buffer() {
    let body = "fn fromCall(n : i64) : i64 {
    var a : i64[] = new i64[n];
    let pa : i64[] = a;
    var b : i64[] = new i64[n];
    let pb : i64[] = b;
    b = make(n);
    return a[0] + b[0];
}
";
    assert_eq!(array_releases_in("fromCall", body), 3);
}
