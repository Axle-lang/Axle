//! Where the container element acquisition lands, counted.
//!
//! `hir_passes::string_acquire` decides, per call site, whether a `string`
//! handed to a consuming container mutator is copied or handed over. Neither
//! answer is visible in a program's output: a needless copy costs an allocation
//! nobody counts, and a wrongly-omitted one is a use-after-free that only shows
//! up as a crash under an allocator that happens to reuse the block. So the
//! decision is asserted on the emitted HIR, by **counting** the clone calls.
//!
//! Counting is the point. "A clone exists somewhere" passes on a program where
//! the wrong call site got it — the same trap `owned_string_elems_ir` fell into
//! with a container destructor's identical release loop. Here the two samples are
//! chosen so the expected count is exact: one call site each, one shape each.

use axle_common::abi::fn_name;
use axle_hir_core::tables::builtins;

use super::support::{emit_hir, workspace_root};

/// A `put` whose argument is a **producer** — `I64::toString(i)`, a fresh buffer
/// no binding holds. Handed over, so no clone.
const HANDS_OVER: &str =
    "tests/samples/compile_pass/ownership/put_of_a_producer_hands_the_buffer_over.axle";

/// A `put` whose argument is a **surviving name** — the caller reads `s` after
/// the call. Copied, so exactly one clone.
const COPIES: &str = "tests/samples/compile_pass/ownership/hashmap_clones_its_string_key.axle";

/// Three named arguments, one per side of the eligibility rule: one dying (handed
/// over), one read again afterwards, and one declared outside the loop that reads
/// it. Two clones.
const NAMED_THREE_WAYS: &str =
    "tests/samples/compile_pass/ownership/put_of_a_dying_name_hands_the_buffer_over.axle";

/// How the HIR dump spells the acquisition. The builtin prints by **id**, not by
/// name (the dump has no name table), so the id is resolved from the same L1
/// table sema resolved it from rather than hard-coded — an append to `BUILTINS`
/// must not silently turn this guard into a search for the wrong call.
fn clone_calls_in_user_fns(hir: &str) -> usize {
    let id = builtins::id_for(fn_name::STRING_CLONE)
        .expect("the __string_clone builtin must resolve to an id")
        .0;
    let needle = format!("@builtin#BuiltinId({id})(");
    let mut count = 0;
    let mut in_user_fn = false;
    for line in hir.lines() {
        if let Some(name) = fn_header_name(line) {
            // A synthesised method carries a `.` or a `::`; a user function does
            // not. The stdlib's own carried bodies must not be counted — the
            // decision under test is the *caller's*.
            in_user_fn = !name.contains('.') && !name.contains("::");
            continue;
        }
        if in_user_fn {
            count += line.matches(&needle).count();
        }
    }
    count
}

/// The function name of a `    <id>: <name> {` dump header, if `line` is one.
fn fn_header_name(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("    ")?;
    let (id, rest) = rest.split_once(": ")?;
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(rest.strip_suffix(" {")?.trim())
}

/// A producer argument is handed over: **zero** clones in the caller.
///
/// Fails if the pass ever widens to "clone unless proven dying" — the shape that
/// costs one allocation and one free per put, on the idiom
/// (`container.add(build())`) real code writes most.
#[test]
fn container_acquire_hands_over_a_producer_without_copying() {
    let hir = emit_hir(&workspace_root().join(HANDS_OVER)).expect("HIR emit for the producer call");
    let n = clone_calls_in_user_fns(&hir);
    assert_eq!(
        n, 0,
        "a producer argument's buffer must be handed over, not copied — {n} \
         clone call(s) found in a user function:\n{hir}"
    );
}

/// A surviving name is copied: **exactly one** clone, at the one call site.
///
/// This is the use-after-free direction. Without it the container takes the
/// caller's buffer and frees it from its own teardown while `s` is still read.
#[test]
fn container_acquire_copies_a_surviving_name_exactly_once() {
    let hir = emit_hir(&workspace_root().join(COPIES)).expect("HIR emit for the named call");
    let n = clone_calls_in_user_fns(&hir);
    assert_eq!(
        n, 1,
        "the one `put` whose source survives must be rewritten to \
         `put(__string_clone(s), …)` — found {n} clone call(s):\n{hir}"
    );
}

/// A dying name is handed over; a surviving one and a loop-hoisted one are copied.
///
/// Exactly two, on three call sites. The count is what separates the three
/// conditions: relaxing the same-block test would drop it to one and open a
/// use-after-free on the hoisted case, while dropping the dying case would raise
/// it to three and cost an allocation per insertion on the idiom real code writes.
#[test]
fn container_acquire_copies_only_the_names_that_outlive_their_call() {
    let hir =
        emit_hir(&workspace_root().join(NAMED_THREE_WAYS)).expect("HIR emit for the named cases");
    let n = clone_calls_in_user_fns(&hir);
    assert_eq!(
        n, 2,
        "of three named `put` arguments only the dying one may be handed over — \
         expected 2 clone calls, found {n}:\n{hir}"
    );
}
