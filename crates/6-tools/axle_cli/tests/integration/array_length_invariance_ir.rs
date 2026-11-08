//! IR-text guard for when a dynamic array's length load may claim
//! `!invariant.load`.
//!
//! The metadata says the word at that address never changes. `realloc_idiom`
//! stamps allocations that grow a block through `__axle_runtime_buffer_realloc`,
//! which extends it in place whenever the allocator can and rewrites exactly
//! that word — so in a program holding one grow, LLVM may answer a post-grow
//! bounds guard from a pre-grow load, at an address the grow may have moved.
//!
//! Both directions are the assertion, because each failure is invisible on its
//! own. Withdrawn where it need not be, every counted loop over a plain array
//! keeps a bounds check LLVM could have folded and no test goes red. Claimed
//! where it must not be, nothing goes red either — until a grown buffer is
//! indexed past its old length.

use axle_codegen::OptLevel;
use axle_common::abi::symbol;

use super::support::{call_needle, emit_ir_raw, workspace_root};

/// No allocation in this program supersedes another, so every length header is
/// written once at allocation and never again.
const NO_GROW: &str = "tests/samples/compile_pass/arrays/new_array_buffer_is_a_dynamic_array.axle";

/// A hand-written `realloc`: allocate bigger, copy the live prefix, free the
/// old block. `realloc_idiom` folds it into one stamped allocation.
const GROWS: &str = "tests/samples/compile_pass/optimize/realloc_growth.axle";

/// The loads of a dynamic array's length header — the only site the gate
/// governs. Keyed on the label codegen gives that load, so a `!invariant.load`
/// on some other load (an RTTI tag, which is genuinely write-once) is not
/// counted as this one.
fn length_loads(ir: &str) -> Vec<&str> {
    ir.lines()
        .map(str::trim)
        .filter(|l| l.contains("= load i64") && l.contains("idx.len.gep"))
        .collect()
}

#[test]
fn test_a_program_that_never_grows_a_buffer_keeps_the_invariance_claim() {
    let ir = emit_ir_raw(&workspace_root().join(NO_GROW), OptLevel::O0)
        .expect("the dynamic-array sample must compile");
    let loads = length_loads(&ir);
    assert!(
        !loads.is_empty(),
        "{NO_GROW} must load a length header, or this guards nothing — IR:\n{ir}"
    );
    let unclaimed: Vec<&&str> = loads
        .iter()
        .filter(|l| !l.contains("!invariant.load"))
        .collect();
    assert!(
        unclaimed.is_empty(),
        "no allocation in this program supersedes another, so every length \
         header is write-once and the claim is owed — these loads lack it:\n{}",
        unclaimed
            .iter()
            .map(|l| l.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn test_a_program_that_grows_a_buffer_withdraws_the_invariance_claim() {
    let ir =
        emit_ir_raw(&workspace_root().join(GROWS), OptLevel::O0).expect("the grow sample compiles");
    // The premise: this program really does hold a stamped grow. Without it the
    // assertion below would hold over a program that simply never grows, which
    // is the other test.
    assert!(
        ir.contains(&call_needle(symbol::BUFFER_REALLOC)),
        "{GROWS} must emit the buffer grow, or the withdrawal below is \
         vacuous — IR:\n{ir}"
    );
    let claimed: Vec<&str> = length_loads(&ir)
        .into_iter()
        .filter(|l| l.contains("!invariant.load"))
        .collect();
    assert!(
        claimed.is_empty(),
        "a grow rewrites the length word in a block it may have moved, \
         so no length load in this program may claim the word never \
         changes — these do:\n{}",
        claimed.join("\n")
    );
}
