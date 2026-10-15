//! An `llvm.assume` is emitted only where the callee can act on it.
//!
//! `hir_analyses::range` proves an interval for a call argument and codegen
//! turns it into `assume(arg >= lo)` + `assume(arg <= hi)`. Those fold the
//! callee's guard away after inlining — when it has one. When it has none they
//! are four instructions per call site with no consumer, and at `-O1`, whose
//! pipeline has no `assume`-consumer, they reach ISel.
//!
//! `hir_analyses::assume_utility` withholds the inert ones. The direction of
//! risk runs the wrong way for a green test to catch: an assume withheld in
//! error loses a real bounds elision, which is a slower binary and not a
//! failing one. So this guard pins **both** sides — the inert assumes gone,
//! and the load-bearing ones still emitted — and
//! `nonneg_upper_bound.rs` / `nonneg_param_interproc.rs` stand as the
//! end-to-end proof that the folds they drive still happen.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/assume_only_where_a_guard_reads_it.axle";
const WRAPPER_SAMPLE: &str =
    "tests/samples/compile_pass/optimize/assume_kept_through_a_forwarding_wrapper.axle";

const REASSIGNED_COPY_SAMPLE: &str =
    "tests/samples/compile_pass/optimize/assume_withheld_for_a_copy_that_is_reassigned.axle";

/// Lines of the raw module read back from a call when looking for the assume that
/// precedes it — the receiver chain and the argument evaluation sit in between.
const ASSUME_LOOKBACK_LINES: usize = 24;

/// The sample calls two methods with the *same* argument shape and the same
/// proven interval, differing only in what each does with the parameter.
#[test]
fn test_assume_emitted_for_a_tested_param_and_withheld_for_a_stored_one() {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O1).expect("raw emit");

    // `guarded` compares its parameter, so the bound discharges the guard —
    // both halves of the interval must be handed to LLVM.
    assert_eq!(
        ir.matches("call void @llvm.assume").count(),
        2,
        "exactly the two assumes feeding `Sink.guarded` may survive — the \
         sign and the upper bound:\n{ir}"
    );

    // The discriminating half: they must precede the *guarded* call, not the
    // storing one. A filter that kept the wrong site would still count two.
    // Match the call forms, not the bare symbol — the `define` lines carry
    // the same name and come first in the module.
    let guarded = ir
        .find("call i64 @Sink.guarded(")
        .expect("the guarded call must be in the module");
    let store = ir
        .find("call void @Sink.store(")
        .expect("the storing call must be in the module");
    let last_assume = ir
        .rfind("call void @llvm.assume")
        .expect("an assume must be emitted");
    assert!(
        store < last_assume && last_assume < guarded,
        "both assumes must sit between the `store` call and the `guarded` \
         call — an assume before `store` is a bound its callee cannot use:\n{ir}"
    );
}

/// `steps` seeds a mutable local from its parameter and reassigns it in the loop, so
/// the comparison and the division it feeds say nothing about the argument. Treating
/// the local as a copy of the parameter would announce a bound no guard reads.
#[test]
fn test_assume_withheld_for_an_argument_the_callee_copies_into_a_reassigned_local() {
    let ir = emit_ir_raw(&workspace_root().join(REASSIGNED_COPY_SAMPLE), OptLevel::O1)
        .expect("raw emit");
    assert!(
        ir.lines()
            .any(|l| l.contains("call") && l.contains("@steps")),
        "the call must be in the module for the absence below to mean anything:\n{ir}"
    );
    assert_eq!(
        ir.matches("call void @llvm.assume").count(),
        0,
        "no bound on `start` may be announced:\n{ir}"
    );
}

/// `appendI32` only widens its parameter and forwards it to `_writeI64`, which
/// compares it. The verdict composes across that edge, so the bound is announced; a
/// filter that read the wrapper alone would call it inert and withhold it.
#[test]
fn test_assume_kept_for_an_argument_a_wrapper_forwards_to_a_comparing_callee() {
    let ir = emit_ir_raw(&workspace_root().join(WRAPPER_SAMPLE), OptLevel::O1).expect("raw emit");
    let lines: Vec<&str> = ir.lines().collect();
    let call = lines
        .iter()
        .position(|l| l.contains("call") && l.contains("appendI32"))
        .expect("the wrapper call must be in the module");
    let preceding = &lines[call.saturating_sub(ASSUME_LOOKBACK_LINES)..call];
    assert!(
        preceding.iter().any(|l| l.contains("@llvm.assume")),
        "the proven bound on the forwarded argument must be announced before the call:\n{ir}"
    );
}
