//! IR-text and run guard: a dynamic array's length load never claims
//! `!invariant.load`.
//!
//! The metadata says the word is unchanged wherever it is dereferenceable. The
//! header is written after the allocator hands the block back, so the claim lets
//! LLVM answer the first length read from the allocator's zero and delete the
//! header stores behind it. The failure shows only once the optimiser has run:
//! a grown buffer comes back the wrong size and the program exits with a wrong
//! code, with no diagnostic anywhere.
//!
//! Three programs cover the three ways a program reaches a header: no grow at
//! all, a folded `realloc` grow, and a hand-written grow that reads its own
//! length. The last also runs at `-O2`, where the miscompile lived.
//!
//! A fourth asks *which* header a length read reaches: a buffer re-bound inside
//! its own loop must be read through the slot's current pointer in every block
//! the declaration does not share, never through the allocation that first
//! filled the slot — the growth freed that one.

use std::fs;

use axle_codegen::OptLevel;

use axle_common::abi::symbol;

use axle_codegen_lowering::labels;

use super::alloc_stats::{build_source_and_run_at, AllocCounter};
use super::ir_text::function_body;
use super::support::{call_needle, emit_ir_raw, workspace_root};

/// No allocation in this program supersedes another.
const NO_GROW: &str = "tests/samples/compile_pass/arrays/new_array_buffer_is_a_dynamic_array.axle";

/// A hand-written `realloc`, folded into one stamped allocation.
const FOLDED_GROW: &str = "tests/samples/compile_pass/optimize/realloc_growth.axle";

/// A method that grows its own buffer by reading `self.data.length`, the shape
/// that returned a zero length at `-O2`.
const READS_OWN_LENGTH: &str =
    "tests/samples/compile_pass/arrays/array_header_written_after_alloc_grows_at_every_level.axle";

/// A buffer the loop re-binds under a guard (`buf = bigger`), the growth folded
/// into a `realloc` that frees the first buffer. Its `.length` reads all sit in
/// the loop's guard and after the loop, in blocks the declaration does not share.
const REBOUND_IN_LOOP: &str =
    "tests/samples/compile_pass/memory/grow_loop_behind_a_guard_releases_every_replaced_buffer.axle";

/// The base pointer of every length-header GEP in `body`, by its SSA name.
fn length_header_bases(body: &str) -> Vec<&str> {
    body.lines()
        .map(str::trim)
        .filter(|l| l.contains(labels::LL_IDX_LEN_GEP) && l.contains("= getelementptr"))
        .filter_map(|l| l.split("ptr %").nth(1))
        .filter_map(|operand| operand.split(',').next())
        .collect()
}

/// The loads of a dynamic array's length header, keyed on the label codegen
/// gives them so a `!invariant.load` on another load (an RTTI tag, which is
/// written once and never read before that) is not counted.
fn length_loads(ir: &str) -> Vec<&str> {
    ir.lines()
        .map(str::trim)
        .filter(|l| l.contains("= load i64") && l.contains("idx.len.gep"))
        .collect()
}

/// Every length load of `sample` at `level`, and a refusal if any claims
/// invariance. An empty set fails too, or the guard would hold over a program
/// that never indexes a dynamic array.
fn assert_no_length_load_claims_invariance(sample: &str, level: OptLevel) {
    let ir = emit_ir_raw(&workspace_root().join(sample), level)
        .unwrap_or_else(|e| panic!("{sample} must compile: {e}"));
    let loads = length_loads(&ir);
    assert!(
        !loads.is_empty(),
        "{sample} must load a length header, or this guards nothing — IR:\n{ir}"
    );
    let claimed: Vec<&&str> = loads
        .iter()
        .filter(|l| l.contains("!invariant.load"))
        .collect();
    assert!(
        claimed.is_empty(),
        "a header is written after its allocation, so no length load may claim \
         the word never changes — these do:\n{}",
        claimed
            .iter()
            .map(|l| l.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn test_a_program_that_never_grows_a_buffer_claims_no_header_invariance() {
    for level in [OptLevel::O0, OptLevel::O2] {
        assert_no_length_load_claims_invariance(NO_GROW, level);
    }
}

#[test]
fn test_a_program_that_folds_a_grow_claims_no_header_invariance() {
    let ir = emit_ir_raw(&workspace_root().join(FOLDED_GROW), OptLevel::O0)
        .expect("the grow sample compiles");
    assert!(
        ir.contains(&call_needle(symbol::BUFFER_REALLOC)),
        "{FOLDED_GROW} must emit the buffer grow, or this covers no grow — IR:\n{ir}"
    );
    assert_no_length_load_claims_invariance(FOLDED_GROW, OptLevel::O0);
}

#[test]
fn test_a_buffer_grown_by_reading_its_own_length_claims_no_header_invariance() {
    for level in [OptLevel::O0, OptLevel::O2] {
        assert_no_length_load_claims_invariance(READS_OWN_LENGTH, level);
    }
}

/// The loop's guard reads `buf.length` after `buf = bigger` freed the first
/// buffer: a pointer cached past the declaring block read the freed header, and
/// the program answered differently from one run to the next.
#[test]
fn test_a_buffer_rebound_in_its_loop_reads_its_length_through_the_slot() {
    let ir = emit_ir_raw(&workspace_root().join(REBOUND_IN_LOOP), OptLevel::O0)
        .expect("the rebound sample compiles");
    let grow = function_body(&ir, "grow");
    let bases = length_header_bases(grow);
    assert!(
        bases.len() >= 2,
        "`grow` reads its length in the loop and after it, or this guards nothing:\n{grow}"
    );
    let through_the_allocation: Vec<&&str> = bases
        .iter()
        .filter(|base| base.starts_with(labels::LL_ARR_HDR_USER_GEP))
        .collect();
    assert!(
        through_the_allocation.is_empty(),
        "a length header is read through the allocation that first filled the slot, \
         in a block the declaration does not share:\n{grow}"
    );
}

#[test]
fn test_a_buffer_grown_by_reading_its_own_length_runs_correctly_at_o2() {
    let source = fs::read_to_string(workspace_root().join(READS_OWN_LENGTH))
        .expect("the sample is readable");
    let (code, stderr) = build_source_and_run_at(
        &source,
        AllocCounter::Uncounted,
        "array_header_after_alloc",
        OptLevel::O2,
    );
    assert_eq!(
        code,
        Some(0),
        "the grown buffer holds the wrong contents at O2\n{stderr}"
    );
}
