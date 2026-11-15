//! Which owned objects a function releases, for the shapes where the owner is
//! chosen at run time or is a name for storage another name also holds.
//!
//! A program that skips one of these releases runs to the end and exits with the
//! right code: the leak or the skipped destructor shows only in a log the object
//! writes, or in an allocation counter. These tests count the release
//! statements the passes emitted, so a shape that loses its release goes red
//! without running anything.
//!
//! Every object carries a destructor, so a stack-resident object still owes one
//! release statement and an arena one a finalizer registration. A shape whose
//! objects may land in the arena counts both, so the count does not depend on
//! the tier the object landed in.

use super::analyze_code_uninlined;
use super::tier_probe::{Placements, Releases};

const RES: &str = "class Res {
    pub(file) v : i64;
    constructor(v : i64) { self.v = v; }
    drop() { self.v = 0; }
}
fn peek(r : Res) : i64 { return r.v; }
";

/// Releases of object storage in `function` of `RES` followed by `functions`.
fn object_releases(functions: &str, function: &str) -> usize {
    let program = analyze_code_uninlined(&[RES, functions].concat());
    Releases::of(&program, function).object_total()
}

/// The teardowns `function` owes its objects, whatever their tier: a release
/// statement for a stack or heap object, a finalizer registration for an arena
/// one, which the rewind drains.
fn object_teardowns(functions: &str, function: &str) -> usize {
    let program = analyze_code_uninlined(&[RES, functions].concat());
    let registered = Placements::of(&program, function)
        .arena
        .iter()
        .filter(|site| site.registers_finalizer)
        .count();
    Releases::of(&program, function).object_total() + registered
}

#[test]
fn test_ternary_of_two_fresh_objects_releases_the_chosen_one() {
    let found = object_releases(
        "fn f(flag : bool) : i64 {
            let a : Res = flag ? new Res(1) : new Res(2);
            return a.v;
        }",
        "f",
    );
    assert!(found >= 1, "{found} release(s)");
}

/// The left side of `??` is `null`, so the fallback is the only object the
/// initialiser can yield and this body made it. A left side that names a place
/// belongs to that place's owner, which makes the whole value unowned here.
#[test]
fn test_nullish_fallback_object_is_released() {
    let found = object_releases(
        "fn f() : i64 {
            let x : Res = (null as Res | null) ?? new Res(3);
            return x.v;
        }",
        "f",
    );
    assert!(found >= 1, "{found} release(s)");
}

#[test]
fn test_match_arm_object_initialiser_is_released() {
    let found = object_releases(
        "fn f(k : i32) : i64 {
            let n : Res = match k {
                1 => new Res(1),
                _ => new Res(2),
            };
            return n.v;
        }",
        "f",
    );
    assert!(found >= 1, "{found} release(s)");
}

#[test]
fn test_temporary_lent_to_a_borrowed_call_param_is_released() {
    let found = object_releases("fn f() : i64 { return peek(new Res(1)); }", "f");
    assert!(found >= 1, "{found} release(s)");
}

#[test]
fn test_object_reassigned_from_another_local_releases_the_old_one_too() {
    let found = object_teardowns(
        "fn f() : i64 {
            let mut prev : Res = new Res(1);
            let cur : Res = new Res(2);
            prev = cur;
            return prev.v;
        }",
        "f",
    );
    assert!(found >= 2, "{found} release(s)");
}

#[test]
fn test_loop_object_stored_into_an_outer_local_releases_the_replaced_one() {
    let found = object_teardowns(
        "fn f() : i64 {
            let mut first : Res = new Res(100);
            for (i of 0..3) {
                let a : Res = new Res(i as i64);
                first = a;
            }
            return first.v;
        }",
        "f",
    );
    assert!(found >= 2, "{found} release(s)");
}

#[test]
fn test_nullable_field_replaced_then_cleared_releases_each_object() {
    let found = object_releases(
        "class Maybe {
            pub(file) cur : Res | null;
            constructor() { self.cur = null; }
            drop() { self.cur = null; }
        }
        fn f() : i64 {
            let mut m : Maybe = new Maybe();
            m.cur = new Res(1);
            m.cur = new Res(2);
            m.cur = null;
            return 0;
        }",
        "f",
    );
    assert!(found >= 3, "{found} release(s)");
}

#[test]
fn test_single_owned_local_is_released_exactly_once() {
    let found = object_releases(
        "fn f() : i64 {
            let a : Res = new Res(1);
            return a.v;
        }",
        "f",
    );
    assert_eq!(found, 1);
}

#[test]
fn test_let_alias_of_an_owned_local_adds_no_second_release() {
    let found = object_releases(
        "fn f() : i64 {
            let a : Res = new Res(1);
            let b = a;
            return b.v;
        }",
        "f",
    );
    assert_eq!(found, 1);
}

#[test]
fn test_object_handed_to_an_own_param_is_not_released_by_the_caller_again() {
    let found = object_releases(
        "fn eat(own r : Res) : i64 { return r.v; }
        fn f() : i64 {
            let a : Res = new Res(1);
            return eat(a);
        }",
        "f",
    );
    assert_eq!(found, 0);
}

#[test]
fn test_own_param_is_released_by_the_callee_that_took_it() {
    let found = object_releases("fn eat(own r : Res) : i64 { return r.v; }", "eat");
    assert_eq!(found, 1);
}

#[test]
fn test_borrowed_param_is_never_released_by_its_callee() {
    let found = object_releases("fn read(r : Res) : i64 { return r.v; }", "read");
    assert_eq!(found, 0);
}
