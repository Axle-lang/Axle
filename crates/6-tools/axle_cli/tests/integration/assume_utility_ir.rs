//! An `llvm.assume` is emitted only where the callee can act on it.
//!
//! `hir_analyses::range` proves an interval for a call argument and codegen
//! turns it into `assume(arg >= lo)` + `assume(arg <= hi)`. Those fold the
//! callee's guard away after inlining — when it has one. When it has none they
//! are four instructions per call site with no consumer, and at `-O1`, whose
//! pipeline is `always-inline,mem2reg,sroa,simplifycfg`, they reach ISel.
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
