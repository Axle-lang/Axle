//! Where the copy of a message view lands when the view outlives the exception.
//!
//! A `catch` binding's exception frees its `message` when the handler lets go,
//! so a view read out of it must be copied before it leaves: a `string | null`
//! binding is the same pointer under another name, and `e?.message` is the same
//! read behind the null guard. Neither is visible in a program's output until
//! the allocator hands the freed bytes back out, and the copy's release is a
//! runtime `axle_string_free` the allocation counters cannot see (the clone is
//! allocated in the user module), so the decision is asserted on the emitted
//! HIR, by **counting** the acquisition calls.
//!
//! The count is per function and exact: each sample has one function holding
//! one view. The control is the plain `.` read at a return, whose copy is the
//! acquisition this counter looks for; it proves the counter sees a clone at
//! all, so a sample asserting one is not passing on a counter that finds
//! nothing anywhere.

use axle_common::abi::fn_name;
use axle_hir_core::tables::builtins;

use super::support::{emit_hir, workspace_root};

/// A view bound to a `string | null` and stored out of the handler.
const NULLABLE: &str = "tests/samples/compile_pass/exceptions/\
exception_message_view_bound_to_nullable_is_released.axle";

/// A view read through `?.` and stored out of the handler.
const GUARDED: &str = "tests/samples/compile_pass/exceptions/\
exception_message_view_read_through_safe_navigation_is_released.axle";

/// The plain `.` read at a return — the acquisition position every other one
/// is measured against.
const PLAIN: &str = "tests/samples/compile_pass/exceptions/\
exception_message_view_return_is_released.axle";

/// How the HIR dump spells the acquisition. The builtin prints by **id**, not
/// by name (the dump has no name table), so the id is resolved from the same L1
/// table sema resolved it from rather than hard-coded — an append to `BUILTINS`
/// must not silently turn this guard into a search for the wrong call.
fn clone_calls_in(hir: &str, function: &str) -> usize {
    let id = builtins::id_for(fn_name::STRING_CLONE)
        .expect("the __string_clone builtin must resolve to an id")
        .0;
    let needle = format!("@builtin#BuiltinId({id})(");
    let mut inside = false;
    let mut seen = false;
    let mut count = 0;
    for line in hir.lines() {
        if let Some(name) = fn_header_name(line) {
            inside = name == function;
            seen |= inside;
            continue;
        }
        if inside {
            count += line.matches(&needle).count();
        }
    }
    assert!(
        seen,
        "the sample must declare `{function}`; a renamed fixture would \
         otherwise make this count vacuous:\n{hir}"
    );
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

fn hir_of(sample: &str) -> String {
    emit_hir(&workspace_root().join(sample)).expect("the message-view sample must compile")
}

/// A view bound to a `string | null` and stored into a binding declared before
/// the handler is copied at that store.
///
/// Without the copy the outer binding names the buffer `axle_exception_free`
/// released, and the sample's next allocation rewrites it under a live reader.
#[test]
fn test_message_view_bound_to_nullable_is_copied_at_the_store() {
    let hir = hir_of(NULLABLE);
    let n = clone_calls_in(&hir, "main");
    assert_eq!(
        n, 1,
        "the nullable view stored out of the handler must be rewritten to \
         `__string_clone(view)` — found {n} acquisition call(s) in `main`:\n{hir}"
    );
}

/// `e?.message` is the same view as `e.message`: the read stored out of the
/// handler is copied exactly once.
#[test]
fn test_message_view_read_through_safe_navigation_is_copied_once() {
    let hir = hir_of(GUARDED);
    let n = clone_calls_in(&hir, "main");
    assert_eq!(
        n, 1,
        "the `?.` view stored out of the handler must be rewritten to \
         `__string_clone(view)` — found {n} acquisition call(s) in `main`:\n{hir}"
    );
}

/// The control: the plain `.` read at a return is copied too, so the counter
/// reads one clone here. Without it the two tests above could be counting a
/// shape the dump never carries at all.
#[test]
fn test_message_view_returned_through_dot_is_still_copied_once() {
    let hir = hir_of(PLAIN);
    let n = clone_calls_in(&hir, "view");
    assert_eq!(
        n, 1,
        "`return n.message` must still be rewritten to `return \
         __string_clone(n.message)` — found {n} acquisition call(s) in `view`:\n{hir}"
    );
}
