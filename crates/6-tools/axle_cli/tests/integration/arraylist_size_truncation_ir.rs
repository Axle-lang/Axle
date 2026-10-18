//! IR-text guard: `ArrayList.size()` narrows an `i64` length to its `i32`
//! return, and that truncation carries no `nsw`.
//!
//! `size()` is `return self.len as i32`. `len` is declared `i64`, and nothing
//! bounds it — `add` grows the backing store with no ceiling — so the accessor's
//! own declared return width is a claim about the container rather than a proof
//! about its field. `nsw` on the truncation would assert the narrowing keeps the
//! operand's value (`sext (trunc nsw x) == x`), and LLVM may act on that
//! promise: a list past `i32::MAX` elements would poison the value, not merely
//! wrap it. Nothing proves the fit, so the truncation must be the plain form.
//!
//! Read on the **raw** module: this is a claim about what codegen emitted, and
//! the `-O1` pipeline would fold the `sext (trunc nsw x)` round trip once the
//! flag were present, hiding the very instruction under test.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str =
    "tests/samples/compile_pass/optimize/arraylist_size_truncation_is_unproven.axle";

fn raw_ir() -> String {
    let path = workspace_root().join(SAMPLE);
    emit_ir_raw(&path, OptLevel::O1).unwrap_or_else(|e| panic!("emit {SAMPLE}: {e}"))
}

/// Every `trunc` instruction the raw module carries.
fn truncations(ir: &str) -> Vec<&str> {
    ir.lines()
        .map(str::trim)
        .filter(|l| l.contains(" = trunc "))
        .collect()
}

/// `size()`'s narrowing must not claim `nsw`.
///
/// The non-vacuity floor is load-bearing: the module must carry the truncation
/// for the assertion to be testing anything, so a `size()` inlined or folded
/// away reports the floor rather than passing on an empty count. Without the
/// fix the sample's `size()` emits `trunc nsw i64 …, i32`, and the flag is what
/// this reads.
#[test]
fn test_arraylist_size_narrowing_carries_no_nsw() {
    let ir = raw_ir();
    let all = truncations(&ir);
    assert!(
        !all.is_empty(),
        "the module must carry `size()`'s narrowing, or this guard tests \
         nothing — an inlined-away truncation would make the assertion below \
         vacuous:\n{ir}"
    );
    let flagged: Vec<&&str> = all.iter().filter(|l| l.contains("nsw")).collect();
    assert!(
        flagged.is_empty(),
        "`size()` narrows an `i64` length nothing bounds, so its `trunc` must \
         not claim `nsw` — that is undefined behaviour, not an optimisation: \
         {flagged:?}\ntruncations found: {all:?}"
    );
}
