//! The releases a loop writes for an owner declared in its body, and for an
//! owner declared before it, read off front-end programs.
//!
//! An owner of the body is released at the end of each turn, and again at each
//! `break` or `continue` that leaves it while still owned. An owner of the
//! enclosing scope is released at the exits that leave that scope, not at the
//! exits of the loop alone.
//!
//! Each body owner is pinned by a second name (`let pinned : i64[] = t;`). An
//! array with no second name can stay in the frame, and then it has no release to
//! count, so the pin keeps the release visible.

use crate::tests::array_releases_in;

/// A `continue` leaves the turn early: the owner is released there, and again at
/// the end of the turn the `continue` skips.
#[test]
fn test_loop_body_owner_left_by_continue_is_released_on_both_exits() {
    let body = "fn skip(n : i64, c : bool) : i64 {
    var total : i64 = 0;
    var i : i64 = 0;
    while (i < n) {
        var t : i64[] = new i64[n];
        t[0] = i;
        let pinned : i64[] = t;
        i = i + 1;
        if (c) { continue; }
        total = total + t[0];
    }
    return total;
}
";
    assert_eq!(array_releases_in("skip", body), 2);
}

/// A loop whose body owner is never left early is released once per turn.
#[test]
fn test_loop_body_owner_with_no_early_exit_is_released_once() {
    let body = "fn each(n : i64) : i64 {
    var total : i64 = 0;
    var i : i64 = 0;
    while (i < n) {
        var t : i64[] = new i64[n];
        t[0] = i;
        let pinned : i64[] = t;
        total = total + t[0];
        i = i + 1;
    }
    return total;
}
";
    assert_eq!(array_releases_in("each", body), 1);
}

/// An owner declared before the loop is not released by the loop's `break`: the
/// release waits for the scope's end, once.
#[test]
fn test_owner_declared_before_a_loop_is_not_released_by_the_loops_break() {
    let body = "fn outside(n : i64, c : bool) : i64 {
    var keep : i64[] = new i64[n];
    let pk : i64[] = keep;
    keep[0] = 1;
    var i : i64 = 0;
    while (i < n) {
        if (c) { break; }
        i = i + 1;
    }
    return keep[0];
}
";
    assert_eq!(array_releases_in("outside", body), 1);
}

/// A `return` from inside the loop leaves the owner declared before it, so that
/// return releases it, and so does the fall-through after the loop.
#[test]
fn test_owner_declared_before_a_loop_is_released_by_a_return_inside_it() {
    let body = "fn leaveEarly(n : i64, c : bool) : i64 {
    var keep : i64[] = new i64[n];
    let pk : i64[] = keep;
    keep[0] = 1;
    var i : i64 = 0;
    while (i < n) {
        if (c) { return keep[0]; }
        i = i + 1;
    }
    return keep[0];
}
";
    assert_eq!(array_releases_in("leaveEarly", body), 2);
}

/// Two loops nested: the inner `break` leaves only the inner body's owner, and the
/// outer body's owner is released when the outer turn ends.
#[test]
fn test_nested_loops_break_releases_only_the_inner_body_owner_early() {
    let body = "fn nest(n : i64, c : bool) : i64 {
    var i : i64 = 0;
    while (i < n) {
        var outerOwner : i64[] = new i64[n];
        outerOwner[0] = i;
        let po : i64[] = outerOwner;
        var j : i64 = 0;
        while (j < n) {
            var inner : i64[] = new i64[n];
            inner[0] = j;
            let pi : i64[] = inner;
            if (c) { break; }
            j = j + 1;
        }
        i = i + 1;
    }
    return 0;
}
";
    assert_eq!(array_releases_in("nest", body), 3);
}

/// A loop that only counts holds no owner, so it releases nothing. The twin is a
/// pinned body owner in a loop of the same shape, which releases once per turn.
#[test]
fn test_loop_with_no_owner_releases_nothing() {
    let counting = "fn count(n : i64) : i64 {
    var i : i64 = 0;
    while (i < n) { i = i + 1; }
    return i;
}
";
    let owning = "fn count(n : i64) : i64 {
    var total : i64 = 0;
    var i : i64 = 0;
    while (i < n) {
        var t : i64[] = new i64[n];
        t[0] = i;
        let pinned : i64[] = t;
        total = total + t[0];
        i = i + 1;
    }
    return total;
}
";
    assert_eq!(array_releases_in("count", counting), 0);
    assert_eq!(array_releases_in("count", owning), 1);
}

/// A value copied out of the owner before a `break` does not keep the owner past
/// the loop: the `break` and the turn's end each release it.
#[test]
fn test_loop_body_owner_left_by_break_after_a_read_is_released_on_both_exits() {
    let body = "fn after(n : i64, c : bool) : i64 {
    var last : i64 = 0;
    var i : i64 = 0;
    while (i < n) {
        var t : i64[] = new i64[n];
        t[0] = i;
        let pinned : i64[] = t;
        last = t[0];
        i = i + 1;
        if (c) { break; }
    }
    return last;
}
";
    assert_eq!(array_releases_in("after", body), 2);
}
