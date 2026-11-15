//! The whole-program fixpoint — mutually inductive facts, verified together.
//!
//! Two kinds of fact here can rest on each other with neither provable first: a
//! **loop invariant** (`n <= v.size()`, re-established each iteration) and an
//! **entry precondition** (`n <= v.size()` at a helper's entry, established by
//! every call site). The helper leaves `n < v.size()` at its exit *only* under
//! its precondition; the caller establishes the precondition *only* under its
//! loop invariant. Neither tier alone reaches it — that is what this fixpoint
//! exists for, and these tests are what prove it does.
//!
//! Each fixture is a `_covered` / `_uncovered` pair on the same shape: the
//! covered one must close, the uncovered one must **not**. The uncovered half is
//! the anti-OOB tripwire — an engine that proved the invariant there would elide
//! a genuinely out-of-range access.

use super::analyze_code;
use crate::hir_analyses::relational::whole_program_verified;

/// The minimal cycle: one loop, one helper. `push` appends past the end and
/// writes in place otherwise, so it guarantees `n < v.size()` at exit given
/// `n <= v.size()` at entry — and the loop re-establishes the precondition.
const SINGLE_LOOP: &str = r#"
use std::collections::ArrayList;

pub fn push(mut v : ArrayList<i64>, n : i32) : void ! IndexOutOfBoundsException {
    if (n < v.size()) {
        v.set(n, 7);
    } else {
        v.add(7);
    }
}

fn main() : i32 ! IndexOutOfBoundsException {
    let v : ArrayList<i64> = new ArrayList<i64>();
    let mut n : i32 = 0;
    while (n < 100) {
        push(v, n);
        n = n + 1;
    }
    return 0;
}
"#;

/// The same cycle with the growing call in an **inner** loop — the shape that
/// needs a nested loop's base case to use the *enclosing* loop's invariant.
const NESTED_LOOP: &str = r#"
use std::collections::ArrayList;

pub fn push(mut v : ArrayList<i64>, n : i32) : void ! IndexOutOfBoundsException {
    if (n < v.size()) {
        v.set(n, 7);
    } else {
        v.add(7);
    }
}

fn main() : i32 ! IndexOutOfBoundsException {
    let v : ArrayList<i64> = new ArrayList<i64>();
    let mut n : i32 = 0;
    let mut outer : i32 = 0;
    while (outer < 10) {
        let mut k : i32 = 0;
        while (k < 5) {
            push(v, n);
            n = n + 1;
            k = k + 1;
        }
        outer = outer + 1;
    }
    return 0;
}
"#;

/// The counter advances **twice** per append, so it outruns the container and
/// `n <= v.size()` is simply false from the second iteration on. Nothing may be
/// verified: proving it would elide a read that really does run off the end.
const COUNTER_OUTRUNS_CONTAINER: &str = r#"
use std::collections::ArrayList;

pub fn push(mut v : ArrayList<i64>, n : i32) : void ! IndexOutOfBoundsException {
    if (n < v.size()) {
        v.set(n, 7);
    } else {
        v.add(7);
    }
}

fn main() : i32 ! IndexOutOfBoundsException {
    let v : ArrayList<i64> = new ArrayList<i64>();
    let mut n : i32 = 0;
    while (n < 100) {
        push(v, n);
        n = n + 2;
    }
    return 0;
}
"#;

/// The helper never grows the container — it only writes in range, faulting
/// otherwise. It therefore guarantees nothing at exit, so the loop invariant has
/// no support and must not be verified.
const HELPER_NEVER_GROWS: &str = r#"
use std::collections::ArrayList;

fn poke(mut v : ArrayList<i64>, n : i32) : void ! IndexOutOfBoundsException {
    v.set(n, 7);
}

fn main() : i32 ! IndexOutOfBoundsException {
    let v : ArrayList<i64> = new ArrayList<i64>();
    let mut n : i32 = 0;
    while (n < 100) {
        poke(v, n);
        n = n + 1;
    }
    return 0;
}
"#;

/// The same closing cycle, but a **trait-dispatched** call exists in the program.
/// A trait call reaches its callee through a vtable and escapes the call-site
/// scan, so the recorded sites are no longer the complete set and an entry
/// precondition discharged over them is unsound. The whole tier must stand down.
const OPEN_WORLD: &str = r#"
use std::collections::ArrayList;

trait Sink {
    fn take(self, n : i32) : void;
}

class Counter : Sink {
    total : i32;
    constructor() { self.total = 0; }
    pub fn take(mut self, n : i32) : void { self.total = self.total + n; }
}

pub fn push(mut v : ArrayList<i64>, n : i32) : void ! IndexOutOfBoundsException {
    if (n < v.size()) {
        v.set(n, 7);
    } else {
        v.add(7);
    }
}

fn drain(s : Sink) : void {
    s.take(1);
}

fn main() : i32 ! IndexOutOfBoundsException {
    let mut c : Counter = new Counter();
    drain(c);
    let v : ArrayList<i64> = new ArrayList<i64>();
    let mut n : i32 = 0;
    while (n < 100) {
        push(v, n);
        n = n + 1;
    }
    return 0;
}
"#;

/// The same closing cycle, plus a second caller of `push` whose body the CFG
/// builder refuses (a `do`/`while`), so none of its calls are recorded. Its `n = 100`
/// violates the precondition the recorded caller establishes.
const UNRECORDED_CALLER: &str = r#"
use std::collections::ArrayList;

pub fn push(mut v : ArrayList<i64>, n : i32) : void ! IndexOutOfBoundsException {
    if (n < v.size()) {
        v.set(n, 7);
    } else {
        v.add(7);
    }
}

pub fn stray(mut v : ArrayList<i64>) : void ! IndexOutOfBoundsException {
    let mut r : i32 = 0;
    do {
        r = r + 1;
    } while (r < 2);
    push(v, 100);
}

fn main() : i32 ! IndexOutOfBoundsException {
    let v : ArrayList<i64> = new ArrayList<i64>();
    let mut n : i32 = 0;
    while (n < 100) {
        push(v, n);
        n = n + 1;
    }
    stray(v);
    return 0;
}
"#;

fn verified(source: &str) -> usize {
    let mut program = analyze_code(source).expect("fixture must analyse");
    whole_program_verified(&mut program)
}

#[test]
fn test_a_single_loop_cycle_verifies_both_kinds_of_fact_together() {
    // The loop invariant and the helper's entry precondition, neither provable
    // alone. Anything less than 2 means one of the two tiers is not
    // participating.
    assert!(
        verified(SINGLE_LOOP) >= 2,
        "the mutually inductive pair must close"
    );
}

#[test]
fn test_a_nested_loop_cycle_still_closes() {
    // The growing call sits in an inner loop, so the inner header's base case
    // has to use the outer header's invariant. Assuming a candidate on its own
    // back edges only — rather than on the whole in-state — is what makes that
    // reading available; assume it everywhere and the base case restates itself.
    assert!(
        verified(NESTED_LOOP) >= 2,
        "the invariant must survive being carried across two headers"
    );
}

#[test]
fn test_a_counter_that_outruns_the_container_verifies_nothing() {
    // The tripwire. `n += 2` against one append per iteration makes
    // `n <= v.size()` false, and an engine that "verified" it would elide a read
    // past the end. The inductive step is what must reject it: the body leaves
    // `n <= v.size() + 1`, not `n <= v.size()`.
    assert_eq!(
        verified(COUNTER_OUTRUNS_CONTAINER),
        0,
        "an invariant the body breaks must not be verified"
    );
}

#[test]
fn test_a_helper_that_never_grows_gives_the_loop_no_support() {
    // Without the callee summary there is nothing to re-establish the invariant
    // with, so the step fails and the whole cycle collapses — the cascade the
    // greatest fixpoint performs when one candidate falls.
    assert_eq!(
        verified(HELPER_NEVER_GROWS),
        0,
        "a loop invariant with no supporting summary must collapse"
    );
}

#[test]
fn test_a_caller_the_cfg_refuses_leaves_the_entry_precondition_unverified() {
    // The tripwire for the unrecorded-caller gate. `stray` is dropped from the
    // solve, so the recorded call sites of `push` are a strict subset of its
    // callers; verifying `n <= v.size()` over them would elide a check that
    // `push(v, 100)` really violates. The loop invariant rests on that
    // precondition, so nothing survives.
    assert_eq!(
        verified(UNRECORDED_CALLER),
        0,
        "a callee with an unrecorded caller must not receive an entry precondition"
    );
}

#[test]
fn test_an_open_world_verifies_nothing() {
    // The tripwire for the closed-world gate. An entry precondition is
    // discharged over the call sites this analysis *recorded*; a trait-dispatched
    // call resolves through a vtable and is never recorded, so an unseen caller
    // could pass a violating argument. Loop invariants alone would survive the
    // weaker gate, but here they are mutually inductive with the preconditions —
    // so the whole tier stands down together.
    assert_eq!(
        verified(OPEN_WORLD),
        0,
        "a vtable-reachable callee makes the recorded call sites incomplete"
    );
}
