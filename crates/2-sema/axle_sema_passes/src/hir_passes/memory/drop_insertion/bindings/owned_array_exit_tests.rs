//! How many times a local heap array is released on the way out of its scope,
//! read off front-end programs: once at the end of the block, once per exit that
//! leaves while it is still owned, and not at all once it has been given away.
//!
//! Each program is a pair of the same shape with one difference in where the
//! owner leaves, so a count that drifts names the exit that changed.

use crate::tests;

const SINK: &str = "fn sink(own b : i64[]) : i64 { return b[0]; }\n";
/// The array releases of `function`, in a program made of `body` and what it calls.
fn array_releases_in(function: &str, body: &str) -> usize {
    tests::array_releases_in(function, &format!("{SINK}{body}"))
}

/// An owner read by a whole-value name and left at the end of the body is
/// released once.
#[test]
fn test_owned_array_read_to_the_end_is_released_once() {
    let body = "fn plain(n : i64) : i64 {
    var a : i64[] = new i64[n];
    a[0] = 1;
    let p : i64[] = a;
    return p[0];
}
";
    assert_eq!(array_releases_in("plain", body), 1);
}

/// The buffer the function returns is handed to the caller, not released here;
/// the same buffer kept by a second name is released at the function's exit.
#[test]
fn test_owned_array_returned_is_not_released_by_its_function() {
    let body = "fn give(n : i64) : i64[] {
    var a : i64[] = new i64[n];
    return a;
}
fn kept(n : i64) : i64 {
    var a : i64[] = new i64[n];
    let p : i64[] = a;
    return p[0];
}
";
    assert_eq!(array_releases_in("give", body), 0);
    assert_eq!(array_releases_in("kept", body), 1);
}

/// An early return leaves the owner too: the return releases it, and so does the
/// fall-through at the end.
#[test]
fn test_owned_array_with_an_early_return_is_released_on_both_exits() {
    let body = "fn early(n : i64, c : bool) : i64 {
    var a : i64[] = new i64[n];
    a[0] = 1;
    let p : i64[] = a;
    if (c) { return 1; }
    return p[0];
}
";
    assert_eq!(array_releases_in("early", body), 2);
}

/// The same early return, taken from a bare block nested in the owner's scope,
/// leaves the owner too.
#[test]
fn test_owned_array_left_by_a_return_in_a_nested_block_is_released_on_both_exits() {
    let body = "fn nested(n : i64, c : bool) : i64 {
    var a : i64[] = new i64[n];
    a[0] = 1;
    let p : i64[] = a;
    {
        if (c) { return 1; }
    }
    return p[0];
}
";
    assert_eq!(array_releases_in("nested", body), 2);
}

/// `SINK` only reads its `own` parameter, so the release stays with the caller on
/// each path that gives the buffer away: one per exit, two in all.
#[test]
fn test_owned_array_given_to_a_read_only_callee_on_every_path_is_released_on_each_exit() {
    let body = "fn both(n : i64, c : bool) : i64 {
    var a : i64[] = new i64[n];
    let pinned : i64[] = a;
    if (c) { return sink(own a); }
    return sink(own a);
}
";
    assert_eq!(array_releases_in("both", body), 2);
}

/// Given away on one path only: the other path still owes the release at its
/// exit.
#[test]
fn test_owned_array_given_to_a_callee_on_one_path_is_released_on_the_other() {
    let body = "fn one(n : i64, c : bool) : i64 {
    var a : i64[] = new i64[n];
    if (c) { let s = sink(own a); return s; }
    return n;
}
";
    assert!(array_releases_in("one", body) >= 1);
}

/// A loop body owner is released at the end of each turn.
#[test]
fn test_owned_array_declared_in_a_loop_body_is_released_once_per_turn() {
    let body = "fn turns(n : i64) : i64 {
    var i : i64 = 0;
    while (i < n) {
        var t : i64[] = new i64[n];
        t[0] = i;
        let pinned : i64[] = t;
        i = i + 1;
    }
    return 0;
}
";
    assert_eq!(array_releases_in("turns", body), 1);
}

/// A `break` leaves the loop with the body owner still held, so it is released
/// there as well as at the end of the turn.
#[test]
fn test_owned_array_in_a_loop_body_left_by_break_is_released_on_both_exits() {
    let body = "fn leave(n : i64, c : bool) : i64 {
    var i : i64 = 0;
    while (i < n) {
        var t : i64[] = new i64[n];
        t[0] = i;
        let pinned : i64[] = t;
        if (c) { break; }
        i = i + 1;
    }
    return 0;
}
";
    assert_eq!(array_releases_in("leave", body), 2);
}
