//! Owners declared inside `match` arms and bare blocks, read as twins against the
//! same owners declared in straight-line code or on a single path.
//!
//! An owner of an arm or of a block is released where the arm or block ends, and
//! again at each exit that leaves it while still owned.

use crate::tests::array_releases_in;

/// A `match` used as a value: its arm that reads the owner keeps it to the scope end.
#[test]
fn test_match_value_arm_reading_an_owner_leaves_it_to_the_scope_end() {
    let body = "fn byArm(n : i64, k : i64) : i64 {
    var a : i64[] = new i64[n];
    let pa : i64[] = a;
    let r : i64 = match k { 0 => 1, _ => a[0], };
    return r;
}
";
    assert_eq!(array_releases_in("byArm", body), 1);
}

/// An owner declared inside one arm is released at the end of that arm.
#[test]
fn test_owner_declared_inside_a_match_arm_is_released_at_the_arm_end() {
    let body = "fn armLocal(n : i64, k : i64) : i64 {
    var r : i64 = 0;
    match k {
        0 => { var t : i64[] = new i64[n]; t[0] = 1; let pt : i64[] = t; r = t[0]; },
        _ => { r = 2; },
    }
    return r;
}
";
    assert_eq!(array_releases_in("armLocal", body), 1);
}

/// Each arm that stores over the owner releases what it displaces. The scope end holds two
/// releases, of which one runs: the first buffer, or the one an arm stored.
#[test]
fn test_owner_replaced_in_a_match_arm_adds_one_release_per_arm() {
    let one_arm = "fn oneArm(n : i64, k : i64) : i64 {
    var a : i64[] = new i64[n];
    let pa : i64[] = a;
    match k {
        0 => { a = new i64[1]; },
        _ => { let q : i64 = 2; },
    }
    return a[0];
}
";
    let both_arms = "fn bothArms(n : i64, k : i64) : i64 {
    var a : i64[] = new i64[n];
    let pa : i64[] = a;
    match k {
        0 => { a = new i64[1]; },
        _ => { a = new i64[2]; },
    }
    return a[0];
}
";
    assert_eq!(array_releases_in("oneArm", one_arm), 3);
    assert_eq!(array_releases_in("bothArms", both_arms), 4);
}

/// An owner of a bare nested block is released at the block's end.
#[test]
fn test_owner_of_a_bare_nested_block_is_released_at_the_block_end() {
    let body = "fn inner(n : i64) : i64 {
    var r : i64 = 0;
    {
        var t : i64[] = new i64[n];
        t[0] = 1;
        let pt : i64[] = t;
        r = t[0];
    }
    return r;
}
";
    assert_eq!(array_releases_in("inner", body), 1);
}

/// A `return` from inside the nested block releases its owner, and the block end
/// releases it again on the other path.
#[test]
fn test_owner_of_a_nested_block_left_by_return_is_released_on_both_exits() {
    let body = "fn innerReturn(n : i64, c : bool) : i64 {
    {
        var t : i64[] = new i64[n];
        t[0] = 1;
        let pt : i64[] = t;
        if (c) { return t[0]; }
    }
    return 0;
}
";
    assert_eq!(array_releases_in("innerReturn", body), 2);
}
