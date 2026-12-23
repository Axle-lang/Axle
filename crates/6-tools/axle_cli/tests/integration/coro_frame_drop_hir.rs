//! A coroutine frame's owned fields, and the null that pairs with each
//! release.
//!
//! The two halves are useless apart and dangerous apart, which is why they are
//! asserted together. Without the descriptor a frame cancelled mid-suspend
//! abandons its payloads. Without the null the *same* descriptor, walked on the
//! completion path where the body already released everything, frees it all a
//! second time.
//!
//! The null is read off the HIR because that is where it is decided — in the IR
//! it is a store among stores, with nothing to say which release it belongs to.
//! The descriptor is read off the IR because that is the form the runtime
//! walks.

use axle_common::abi::{symbol, SLOT_DROP_ARRAY};

use axle_codegen::OptLevel;
use axle_codegen_lowering::labels;

use super::support::{emit_hir, emit_ir_raw, workspace_root};

/// How `HirStmtKind::DropOwnedObject` prints.
const RELEASE: &str = "drop_owned";

const SAMPLE: &str =
    "tests/samples/compile_pass/concurrency/timeout_releases_an_owned_frame_field.axle";

/// A coroutine whose frame holds an owned `T[]` across a suspension.
const ARRAY_SAMPLE: &str =
    "tests/samples/compile_pass/concurrency/timeout_releases_an_array_frame_field.axle";

/// A join cancelled by `.timeout`; its frame's one owned slot is the collector.
const JOIN_SAMPLE: &str = "tests/samples/compile_pass/concurrency/future_all_timeout_cancel.axle";

/// The body of the named function in `sample`'s HIR dump.
fn coroutine_body(sample: &str, name: &str) -> String {
    let path = workspace_root().join(sample);
    let hir = emit_hir(&path).unwrap_or_else(|e| panic!("{sample} must compile: {e}"));
    let header = format!(" {name} {{");
    let body: String = hir
        .lines()
        .skip_while(|l| !l.ends_with(&header))
        .take_while(|l| !l.starts_with("    },"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!body.is_empty(), "no `{name}` in the HIR:\n{hir}");
    body
}

/// The frame field a release statement names, as the dump spells it
/// (`param#0.field#3`).
fn released_field(line: &str) -> &str {
    let inside = line
        .rsplit_once('(')
        .map(|(_, rest)| rest)
        .unwrap_or_else(|| panic!("a release takes an operand: {line}"));
    inside
        .split_once(')')
        .map(|(f, _)| f)
        .unwrap_or_else(|| panic!("a release takes an operand: {line}"))
}

/// Every release of an owned frame field is followed by a null store to that
/// same field.
///
/// Asserted as adjacency, not as presence: a null somewhere else in the body
/// would satisfy a "does it appear" test while leaving a window in which the
/// slot still holds a pointer the body has already freed — and a teardown
/// landing in that window frees it twice.
#[test]
fn test_a_released_frame_field_is_nulled_at_the_release() {
    let body = coroutine_body(SAMPLE, "machine holds$machine");
    let lines: Vec<&str> = body.lines().map(str::trim).collect();

    let releases: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with(RELEASE))
        .map(|(i, _)| i)
        .collect();
    assert!(
        !releases.is_empty(),
        "the sample must release an owned frame field — body was:\n{body}"
    );
    for i in releases {
        let expected = format!("{} = null;", released_field(lines[i]));
        assert_eq!(
            lines.get(i + 1).copied(),
            Some(expected.as_str()),
            "the release on line {i} must be followed by its own null store — \
             body was:\n{body}"
        );
    }
}

/// The other half: the field reaches the teardown descriptor codegen hands the
/// runtime, so a cancel releases what the body never got to.
///
/// The control for the test above — a body that nulls a field nothing records
/// would pass that one and still leak on every cancel.
#[test]
fn test_the_owned_frame_field_reaches_the_teardown_descriptor() {
    let path = workspace_root().join(SAMPLE);
    let ir = emit_ir_raw(&path, OptLevel::O0).unwrap_or_else(|e| panic!("{SAMPLE}: {e}"));
    assert!(
        ir.contains("@axle.frame.drops."),
        "the frame's owned fields must reach codegen's descriptor — IR:\n{ir}"
    );
    assert!(
        ir.contains("x { i64, i64, ptr }"),
        "the descriptor entries carry an offset, a kind and a destructor — IR:\n{ir}"
    );
}

/// A frame's owned array is released like any other owned field: its release in
/// the body is followed by a null store to the same slot, which is what keeps the
/// completion path from freeing the buffer a second time.
#[test]
fn test_a_released_array_frame_field_is_nulled_at_the_release() {
    let body = coroutine_body(ARRAY_SAMPLE, "machine holds$machine");
    let lines: Vec<&str> = body.lines().map(str::trim).collect();
    let releases: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with("drop_array[") || l.starts_with("free_array("))
        .map(|(i, _)| i)
        .collect();
    assert!(
        !releases.is_empty(),
        "the sample must release an owned array frame field — body was:\n{body}"
    );
    for i in releases {
        let expected = format!("{} = null;", released_field(lines[i]));
        assert_eq!(
            lines.get(i + 1).copied(),
            Some(expected.as_str()),
            "the array release on line {i} must be followed by its own null store — \
             body was:\n{body}"
        );
    }
}

/// The array field reaches the descriptor with the array kind, and the entry's
/// destructor word names a function that frees the buffer.
///
/// The control for the test above: a body that nulls an array slot nothing
/// records would pass it and still leak on every cancel. Without the array kind
/// the entry is not written at all, so the discriminant is what turns red.
#[test]
fn test_an_owned_array_frame_field_reaches_the_descriptor_with_its_own_release() {
    let path = workspace_root().join(ARRAY_SAMPLE);
    let ir = emit_ir_raw(&path, OptLevel::O0).unwrap_or_else(|e| panic!("{ARRAY_SAMPLE}: {e}"));
    let entry = format!(
        "i64 {SLOT_DROP_ARRAY}, ptr @{}",
        symbol::ARRAY_DROP_THUNK_PREFIX
    );
    assert!(
        ir.contains(&entry),
        "the array slot must carry the array kind and the function that releases it — IR:\n{ir}"
    );
    let define = format!("define internal void @{}", symbol::ARRAY_DROP_THUNK_PREFIX);
    let release: String = ir
        .lines()
        .skip_while(|l| !l.starts_with(&define))
        .take_while(|l| !l.starts_with('}'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !release.is_empty(),
        "the descriptor names a function nothing defines — IR:\n{ir}"
    );
    assert!(
        release.contains(labels::LL_ARR_FREE_GUARD_NULL),
        "the function must guard the buffer — body:\n{release}"
    );
    assert!(
        release.contains(&format!("call void @{}(", symbol::FREE)),
        "the function must free the buffer it guards — body:\n{release}"
    );
}

/// A join frame reaches the teardown with its collector slot, paired with the
/// collector's release kind.
///
/// A join cancelled mid-suspend runs no terminal step, so the descriptor is the
/// collector's sole release. The sample's run half catches the converse: a slot
/// left non-null after a terminal step, freed twice.
#[test]
fn test_the_join_frame_descriptor_names_its_collector() {
    let path = workspace_root().join(JOIN_SAMPLE);
    let ir = emit_ir_raw(&path, OptLevel::O0).unwrap_or_else(|e| panic!("{JOIN_SAMPLE}: {e}"));
    let line = ir
        .lines()
        .find(|l| l.contains("@axle.join.frame.drops"))
        .unwrap_or_else(|| panic!("the join frame must carry a teardown descriptor — IR:\n{ir}"));
    let entry = format!("i64 8, i64 {}", axle_common::abi::SLOT_DROP_JOIN_STATE);
    assert!(
        line.contains(&entry),
        "the collector slot (offset 8) carries the collector's release — line:\n{line}"
    );
    // A descriptor built and never handed to `axle_coro_create` would satisfy
    // the entry assertions above and still leak on every cancel.
    assert!(
        ir.matches("@axle.join.frame.drops").count() >= 2,
        "the descriptor must reach the `axle_coro_create` call, not only be \
         defined — IR:\n{ir}"
    );
}

/// The join-resume reads the collector's results in place and reclaims the
/// collector without a verdict of its own.
///
/// The collector owns the results buffer and knows whether the join threw, so
/// the finish call carries the collector and nothing else.
#[test]
fn test_the_join_resume_reads_results_in_place_and_finishes_without_a_verdict() {
    let path = workspace_root().join(JOIN_SAMPLE);
    let ir = emit_ir_raw(&path, OptLevel::O0).unwrap_or_else(|e| panic!("{JOIN_SAMPLE}: {e}"));
    let results = format!("@{}(", symbol::JOIN_RESULTS);
    assert!(
        ir.contains(&results),
        "the resume must read the results off the collector — IR:\n{ir}"
    );
    let finish = format!("@{}(", symbol::JOIN_FINISH);
    let finish_lines: Vec<&str> = ir.lines().filter(|l| l.contains(&finish)).collect();
    assert!(
        !finish_lines.is_empty(),
        "the resume must reclaim the collector — IR:\n{ir}"
    );
    for line in finish_lines {
        assert!(
            !line.contains(", i64"),
            "the finish takes the collector alone — line:\n{line}"
        );
    }
}
