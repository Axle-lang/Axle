//! Who releases the storage a parameter names, read off a program the real
//! front end produced.
//!
//! The end-to-end guards run the binary, and an exit code sees only one of the
//! two directions: a double free crashes, a leak does not. These tests count the
//! releases the pass emitted, so both directions are separated — `0` where the
//! caller owns the storage, exactly `1` where the callee does.
//!
//! One table, read twice. The borrowed half is the caller's buffer named inside
//! the callee; the `own` half is the callee's, named or not. Every row is a
//! shape the pass must get right: a re-bind that would double-free, a parameter
//! nobody releases, a hand-off that releases twice.

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use super::{analyze_code, count_stmts};

/// How many storage releases the named function's body carries — every shape
/// the ledger emits, so an object and a buffer are counted by one reading.
fn releases(program: &HirProgram, function: &str) -> usize {
    count_stmts(program, function, |kind| {
        matches!(
            kind,
            HirStmtKind::FreeArray { .. }
                | HirStmtKind::DropArray { .. }
                | HirStmtKind::DropOwnedObject { .. }
                | HirStmtKind::DropTraitObject { .. }
                | HirStmtKind::StackDtor { .. }
        )
    })
}

const REBIND: &str = "fn borrowed(xs : i64[]) : i64 { var b = xs; return b[0]; }\n\
                      fn borrowed_twice(xs : i64[]) : i64 { var b = xs; var c = b; return c[0]; }\n\
                      fn owned(own xs : i64[]) : i64 { var b = xs; return b[0]; }\n";

/// A borrowed parameter's buffer belongs to the caller, however many names the
/// callee gives it.
///
/// `Borrowed` and `Mutable` both read "caller retains ownership", so a release
/// here is the second one on that buffer — and the crash lands in the caller,
/// on a line that did nothing wrong.
#[test]
fn test_drop_insertion_borrowed_array_parameter_is_not_released_by_the_callee() {
    let program = analyze_code(REBIND).expect("the fixture compiles");

    assert_eq!(
        releases(&program, "borrowed"),
        0,
        "the caller releases this buffer at its own scope exit"
    );
    assert_eq!(
        releases(&program, "borrowed_twice"),
        0,
        "the collapse is transitive — a third name claims nothing either"
    );
}

/// The other direction, and the reason the two are one test file: `own`
/// transfers, so the callee owes exactly one release.
///
/// Without this half, withholding the release from *both* conventions passes
/// the borrowed test and leaks in silence.
#[test]
fn test_drop_insertion_owned_array_parameter_is_released_exactly_once() {
    let program = analyze_code(REBIND).expect("the fixture compiles");

    assert_eq!(
        releases(&program, "owned"),
        1,
        "an `own` parameter is this scope's to release, and once"
    );
}

/// The **buffer** releases alone — `FreeArray` / `DropArray`. Separate from
/// [`releases`] because a container's teardown is a release too, and the
/// question "who frees this buffer" is not answered by counting both.
fn buffer_releases(program: &HirProgram, function: &str) -> usize {
    count_stmts(program, function, |kind| {
        matches!(
            kind,
            HirStmtKind::FreeArray { .. } | HirStmtKind::DropArray { .. }
        )
    })
}

/// The `own` table. Every row is `(function, expected releases)`, and the
/// function bodies differ only in what they do with the parameter.
const OWNED: &str = "class Box { pub(file) v : i64; constructor(v : i64) { self.v = v; } }\n\
     class Holder { pub(file) buf : i64[]; constructor(buf : i64[]) { self.buf = buf; } }\n\
     fn sink(own ys : i64[]) : i64 { return ys[0]; }\n\
     fn arr_bare(own xs : i64[]) : i64 { return xs[0]; }\n\
     fn arr_rebound(own xs : i64[]) : i64 { var b = xs; return b[0]; }\n\
     fn arr_rebound_twice(own xs : i64[]) : i64 { var b = xs; var c = b; return c[0]; }\n\
     fn arr_freed(own xs : i64[]) : i64 { let v = xs[0]; drop xs; return v; }\n\
     fn arr_rebound_then_freed(own xs : i64[]) : i64 { var b = xs; let v = b[0]; drop xs; return v; }\n\
     fn arr_forwarded(own xs : i64[]) : i64 { return sink(own xs); }\n\
     fn arr_rebound_then_forwarded(own xs : i64[]) : i64 { var b = xs; let v = b[0]; return sink(own xs) + v - v; }\n\
     fn arr_handed_back(own xs : i64[]) : i64[] { return xs; }\n\
     fn arr_parked(own xs : i64[]) : i64 { let h = new Holder(xs); return h.buf[0]; }\n\
     fn obj_bare(own b : Box) : i64 { return b.v; }\n\
     fn obj_rebound(own b : Box) : i64 { var c = b; return c.v; }\n\
     fn obj_handed_back(own b : Box) : Box { return b; }\n\
     fn borrowed_rebound(xs : i64[]) : i64 { var b = xs; return b[0]; }\n\
     fn shared_kept(own s : Shared<Box>) : i64 { var c = s; return c.v; }\n\
     fn hand_back(own b : Box) : Box { return b; }\n\
     fn hand_back_rebound(own b : Box) : Box { var c = b; if (c.v < 0) { return c; } return b; }\n\
     fn caller_of_hand_back() : i64 { let x = hand_back(new Box(1)); return x.v; }\n\
     fn caller_of_hand_back_rebound() : i64 { let x = hand_back_rebound(new Box(1)); return x.v; }\n";

/// **The callee owes the release, whether or not it writes the parameter down.**
///
/// `own` transfers, so the caller stops releasing it. A parameter the body only
/// reads through had no declaration to be released from, and a `let b = xs`
/// re-bind rescued the buffer shape but not the object one — different
/// declaration paths, same missing fact.
#[test]
fn test_drop_insertion_own_parameter_kept_by_the_callee_is_released_once() {
    let program = analyze_code(OWNED).expect("the fixture compiles");
    for f in [
        "arr_bare",
        "arr_rebound",
        "arr_rebound_twice",
        "obj_bare",
        "obj_rebound",
    ] {
        assert_eq!(
            releases(&program, f),
            1,
            "{f}: this scope is the sole owner, so it owes exactly one release"
        );
    }
}

/// **A parameter handed on is released by whoever received it — and by nobody
/// here.**
///
/// Each row is a different producer's position: a hand-written `free`, a
/// forward to another `own` callee, a return, a store into a container. All
/// four were invisible while the fact was filed under a `LocalId` a parameter
/// does not have, so a re-bind was granted a release of storage already given
/// away — `let b = xs; drop xs;` exited 127.
#[test]
fn test_drop_insertion_own_parameter_handed_on_is_released_by_nobody_here() {
    let program = analyze_code(OWNED).expect("the fixture compiles");
    for f in [
        "arr_freed",
        "arr_rebound_then_freed",
        "arr_forwarded",
        "arr_rebound_then_forwarded",
        "arr_handed_back",
        "obj_handed_back",
    ] {
        assert_eq!(
            releases(&program, f),
            0,
            "{f}: the storage was handed on, so no release is owed here"
        );
    }
}

/// Parking the parameter in a container is the row the plain count cannot read:
/// `let h = new Holder(xs);` releases **`h`**, and `h`'s teardown is what frees
/// the buffer. So the assertion is about the buffer specifically — one release,
/// and it belongs to the container.
#[test]
fn test_drop_insertion_own_parameter_parked_in_a_container_is_freed_by_it() {
    let program = analyze_code(OWNED).expect("the fixture compiles");
    assert_eq!(
        buffer_releases(&program, "arr_parked"),
        0,
        "the buffer is `h.buf` now, and `h`'s teardown releases it"
    );
    assert_eq!(
        releases(&program, "arr_parked"),
        1,
        "and that teardown is the one release this body carries"
    );
}

/// **An `own` parameter the body re-binds releases every value it holds.**
///
/// The caller's buffer, the buffer each store supersedes, and the one it holds
/// at the return: three buffers, three releases. The slot being a parameter's
/// is what hid the stores from the reclaim, which only ever looked at locals —
/// two of the three leaked.
#[test]
fn test_drop_insertion_own_parameter_written_by_the_body_releases_each_value() {
    let program = analyze_code(
        "fn churn(own xs : i64[]) : i64 { var curXs = xs;\n\
             curXs = new i64[4];\n\
             curXs[0] = 2;\n\
             curXs = new i64[4];\n\
             return curXs[0];\n\
         }\n",
    )
    .expect("the fixture compiles");
    assert_eq!(
        buffer_releases(&program, "churn"),
        3,
        "two superseded values, reclaimed at their stores, and the final one at the exit"
    );
}

/// The borrowed row of the same table, so the two conventions are read side by
/// side: `own` owes one, borrowed owes none, and the difference is the
/// convention rather than the shape of the body — both are `let b = xs`.
#[test]
fn test_drop_insertion_borrowed_and_owned_differ_only_by_the_convention() {
    let program = analyze_code(OWNED).expect("the fixture compiles");
    assert_eq!(releases(&program, "borrowed_rebound"), 0);
    assert_eq!(releases(&program, "arr_rebound"), 1);
}

/// A strong-refcounted parameter is not on this ledger at all, `own` or not.
///
/// Its discipline is exactly-*balanced* rather than exactly-once — every alias
/// keeps its own `RefcountDec`, paired with the `RefcountInc` `refcount_balance`
/// prepends — so filing one release against the backing would drop a dec an
/// alias legitimately owes. The exclusion is stated in `owned_param_verdicts`,
/// and this is what holds it: no single-owner release is emitted here, whatever
/// the parameter's convention says.
#[test]
fn test_drop_insertion_own_shared_parameter_gets_no_single_owner_release() {
    let program = analyze_code(OWNED).expect("the fixture compiles");
    assert_eq!(
        releases(&program, "shared_kept"),
        0,
        "a `Shared<T>` is released by its count, not by a ledger claim"
    );
}

/// **An `own` parameter handed back is the caller's to release.**
///
/// Sole ownership has two provenances, and only one was being read. `own`
/// transferred the object in — the caller withheld its release at the argument,
/// and the callee withholds its own because returning it is a hand-off — so
/// nobody released it and the object leaked on both sides at once: the caller
/// saw a call it could not prove fresh, the callee saw a parameter it had given
/// away.
///
/// Both directions are asserted here, because the callee's zero is what makes
/// the caller's one safe rather than a double free.
#[test]
fn test_drop_insertion_object_handed_back_from_an_own_param_is_released_by_the_caller() {
    let program = analyze_code(OWNED).expect("the fixture compiles");
    for f in ["hand_back", "hand_back_rebound"] {
        assert_eq!(
            releases(&program, f),
            0,
            "{f}: the object was handed back, so this scope releases nothing"
        );
    }
    for f in ["caller_of_hand_back", "caller_of_hand_back_rebound"] {
        assert_eq!(
            releases(&program, f),
            1,
            "{f}: binding the result makes this scope its only owner"
        );
    }
}

/// The refusal the widening must not touch — and the only one still reachable
/// from the source language.
///
/// A returned *borrowed* parameter and a returned field are both E0513, so the
/// alias shapes this analysis was written to refuse have mostly stopped being
/// expressible. `return self` has not: builder chaining is the idiom, the
/// receiver is the caller's object, and releasing the binding of the result
/// would be the second release of it. The receiver is therefore excluded from
/// the transfer whatever its declared ownership says, and this is what holds
/// that: without it the first test cannot separate "reads the convention" from
/// "trusts any returned parameter".
#[test]
fn test_drop_insertion_object_returned_from_self_stays_an_alias() {
    let program = analyze_code(
        "class Node {
             pub(file) v : i64;
             constructor(v : i64) { self.v = v; }
             drop() { }
             pub fn chain(self) : Node { return self; }
         }
         fn use_it() : i64 { var n = new Node(1); var c = n.chain(); return c.v; }
",
    )
    .expect("the fixture compiles");

    assert_eq!(
        releases(&program, "Node.chain"),
        0,
        "a returned `this` is the caller's object, not this frame's"
    );
    assert_eq!(
        releases(&program, "use_it"),
        1,
        "one release, and it is `n`'s — `c` names the same object and gets none"
    );
}

const SCRUTINISED: &str = "class Guard {
     pub weight : i64;
     constructor(weight : i64) { self.weight = weight; }
 }
 enum Slot { Kept(Guard), Replaced(Guard), }
 fn pick(slot : Slot, fallback : i64) : Guard {
     return match slot {
         Slot::Kept(guard) => guard,
         Slot::Replaced(ignored) => new Guard(fallback),
     };
 }
 fn weigh(slot : Slot) : i64 {
     return match slot {
         Slot::Kept(guard) => guard.weight,
         Slot::Replaced(guard) => guard.weight,
     };
 }
 fn weigh_then_pick(slot : Slot, fallback : i64) : Guard {
     let weight : i64 = weigh(slot);
     return match slot {
         Slot::Kept(guard) => guard,
         Slot::Replaced(ignored) => new Guard(fallback + weight),
     };
 }
";

/// How many tag-keyed enum releases the named function's body carries.
fn enum_releases(program: &HirProgram, function: &str) -> usize {
    count_stmts(program, function, |kind| {
        matches!(kind, HirStmtKind::DropEnumPayload { .. })
    })
}

/// **An enum parameter whose payload the body hands back is the body's to
/// release.**
///
/// Handing one variant's payload back makes every caller give the whole enum
/// up, so the payload of the variant that is *not* handed back had no releaser
/// at all. The body takes the enum over and owes its release.
#[test]
fn test_drop_insertion_enum_parameter_handed_back_by_a_match_is_released_by_the_callee() {
    let program = analyze_code(SCRUTINISED).expect("the fixture compiles");

    assert_eq!(
        enum_releases(&program, "pick"),
        1,
        "the callers surrendered the enum: the unyielded payload is released here"
    );
}

/// The two twins that keep the take-over honest. A body that only reads the
/// payload leaves the enum to its caller; and a body that reads the parameter
/// a second time cannot take it over, since that reading would meet the slot
/// the handed-back binder cleared.
#[test]
fn test_drop_insertion_enum_parameter_read_or_read_twice_stays_the_callers() {
    let program = analyze_code(SCRUTINISED).expect("the fixture compiles");

    assert_eq!(
        enum_releases(&program, "weigh"),
        0,
        "a borrow that reads the payload releases nothing"
    );
    assert_eq!(
        enum_releases(&program, "weigh_then_pick"),
        0,
        "a second reading of the parameter rules the take-over out"
    );
}
