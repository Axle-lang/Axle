//! An unchecked access dominates nothing: the checked `a[i]` after an
//! `unsafe { getUnchecked(a, i) }` keeps its bounds trap.
//!
//! `bounds_dom` elides a guard when an identical access already emitted one.
//! An access stamped `Elided` on the programmer's word emitted none, so
//! seeding the dominator set from it would strip the trap off a plain,
//! non-`unsafe` read below — the hazard `unsafe` was meant to confine to its
//! own site. Read as `LlvmRaw`, the module before the pass pipeline, so the
//! trap's presence is sema's decision and not the optimiser's.

use axle_common::abi::symbol;

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, function_body, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/unsafe/unchecked_access_dominates_nothing.axle";

/// The checked read keeps its trap: exactly one `axle_panic_oob` call in
/// `probe` — the `a[i]` — while the unchecked read before it emits none.
#[test]
fn test_checked_access_after_an_unchecked_one_keeps_its_bounds_trap() {
    let sample = workspace_root().join(SAMPLE);
    let ir = emit_ir_raw(&sample, OptLevel::O0).expect("raw IR of the sample");
    let body = function_body(&ir, "probe");
    let traps = body.matches(&format!("@{}(", symbol::PANIC_OOB)).count();
    assert_eq!(
        traps, 1,
        "the checked `a[i]` after an unchecked read keeps its trap, and the \
         unchecked read has none:\n{body}"
    );
}
