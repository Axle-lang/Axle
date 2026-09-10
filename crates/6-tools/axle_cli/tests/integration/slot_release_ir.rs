//! A container that retires a slot releases what the slot held.
//!
//! Every other element release hangs off a store — the reclaim ahead of
//! `self.<arr>[i] = v`, the destructor's walk at teardown. An open-addressing
//! removal has neither, and `releaseSlot` is how the container says the slot is
//! unreachable.
//!
//! What its absence costs is a leak, which the compile-and-run corpus cannot see:
//! the exit code is identical, and teardown does cover a tombstoned slot, so the
//! window is exactly *remove, then rehash*. The guard has to read the emitted
//! release itself.
//!
//! The POD half is what gives the owned half meaning: a release on an element
//! that owns nothing must lower to no code, and asserting only the owned half
//! would pass on a lowering that released unconditionally — freeing a live value.
use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/collections/hashmap_remove_releases_the_key.axle";

/// The body of the function whose `define` line contains `needle`.
fn body_of<'a>(ir: &'a str, needle: &str) -> &'a str {
    let start = ir
        .lines()
        .position(|l| l.starts_with("define") && l.contains(needle))
        .unwrap_or_else(|| panic!("no `define` for {needle} in the module"));
    let mut end = start;
    for (i, l) in ir.lines().enumerate().skip(start + 1) {
        if l.starts_with('}') {
            end = i;
            break;
        }
    }
    let lo = ir.lines().take(start).map(|l| l.len() + 1).sum::<usize>();
    let hi = ir.lines().take(end).map(|l| l.len() + 1).sum::<usize>();
    &ir[lo..hi]
}

fn raw() -> String {
    emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O1).expect("raw emit")
}

/// An owned `string` element: the release frees the retired key and clears the
/// slot. Both halves are asserted — a free without the clear leaves the slot
/// pointing at freed memory, and the reclaim ahead of the next store into it
/// would free that pointer a second time.
#[test]
fn test_remove_of_an_owned_element_frees_it_and_clears_the_slot() {
    let ir = raw();
    let body = body_of(&ir, "HashMap<string, i64>.remove");
    assert_eq!(
        body.matches("call void @axle_string_free").count(),
        1,
        "the retired key is released exactly once — the container's own copy, \
         not the caller's argument:\n{body}"
    );
    assert!(
        body.contains("store ptr null"),
        "the slot must be cleared as well: left holding a freed pointer, the \
         reclaim ahead of the next store into it frees the same block twice:\n{body}"
    );
}

/// A POD element owns nothing, so the same source call must lower to nothing.
/// Without this half the assertions above would hold on a lowering that released
/// unconditionally — which would free a live `i64`.
#[test]
fn test_remove_of_a_pod_element_emits_no_release() {
    let ir = raw();
    let body = body_of(&ir, "HashMap<i64, i64>.remove");
    assert_eq!(
        body.matches("call void @axle_string_free").count(),
        0,
        "a POD element owes no release:\n{body}"
    );
    assert!(
        !body.contains("store ptr null"),
        "and no clear either — the clear exists to stop a double free of \
         something owned, and an `i64` slot owns nothing:\n{body}"
    );
}
