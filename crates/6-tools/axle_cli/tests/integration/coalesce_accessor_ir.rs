//! IR-text guard for `hir_analyses::accessor_coalesce`: a `list.get(i) ?? d`
//! that no proof discharges is lowered through the accessor's own guard, so the
//! `T | null` aggregate the callee builds and the caller unpicks never exists.
//!
//!   * `coalesce_bounded_accessor_covered.axle` — plain, repeatable operands.
//!   * `..._uncovered_trapping_index.axle` — the index divides, so evaluating it
//!     twice could trap twice.
//!   * `..._uncovered_effectful_index.axle` — the index is a call, so evaluating
//!     it twice would tick twice.
//!
//! Two views, for two reasons. The module codegen emitted shows what sema
//! licensed — a call to `get` is there or it is not — and the controls keep theirs
//! whatever LLVM would later do with them. The optimised module shows the
//! property the rewrite exists for: no tagged aggregate survives in the functions
//! that read through it, which LLVM does not achieve on its own once the box
//! straddles a block boundary.

use axle_codegen::OptLevel;

use super::ir_counts::{accessor_calls, nullable_boxes};
use super::support::{function_body, ir_at, raw_ir};

const COVERED: &str = "tests/samples/compile_pass/optimize/coalesce_bounded_accessor_covered.axle";
const TRAPPING: &str =
    "tests/samples/compile_pass/optimize/coalesce_bounded_accessor_uncovered_trapping_index.axle";
const EFFECTFUL: &str =
    "tests/samples/compile_pass/optimize/coalesce_bounded_accessor_uncovered_effectful_index.axle";

/// Calls to an `ArrayList` `get` accessor in the emitted module; the controls'
/// non-zero counts are what prove the recognition still matches.
fn get_calls(ir: &str) -> usize {
    accessor_calls(ir, "get")
}

#[test]
fn test_unbounded_coalesce_read_is_opened_into_its_guard() {
    let calls = get_calls(&raw_ir(COVERED));
    assert_eq!(
        calls, 0,
        "every `get(i) ?? d` in the covered sample has repeatable operands, so \
         none keeps a call to the accessor: {calls} found"
    );
}

#[test]
fn test_trapping_index_keeps_the_accessor_call() {
    let calls = get_calls(&raw_ir(TRAPPING));
    assert!(
        calls > 0,
        "an index that divides must not be evaluated twice - without this half \
         the covered assertion would also pass on a build that opens every read, \
         or on a callee name this scan does not recognise"
    );
}

#[test]
fn test_effectful_index_keeps_the_accessor_call() {
    let calls = get_calls(&raw_ir(EFFECTFUL));
    assert!(
        calls > 0,
        "an index with an effect must be evaluated exactly once, so the read \
         keeps the call"
    );
}

#[test]
fn test_optimised_covered_readers_hold_no_nullable_box() {
    let ir = ir_at(COVERED, OptLevel::O2);
    for reader in ["probe64", "probe32", "probeLazy", "main"] {
        let boxes = nullable_boxes(function_body(&ir, reader));
        assert_eq!(
            boxes, 0,
            "`{reader}` reads through the accessor's guard, so no `{{ i1, iN }}` \
             aggregate may be left in it: {boxes} found\n{ir}"
        );
    }
}
