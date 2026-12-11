//! `unroll.disable` reaches only an outer loop whose inner loop is heavy.
//!
//! `hir_analyses::loop_unroll` caps the unroll of a small-trip outer loop that
//! wraps a heavy inner loop, and codegen turns the stamp into
//! `llvm.loop.unroll.disable` on the back-edge. An inner loop proven to run only
//! a few times is not heavy: the nest is cheap to flatten whole, so the cap would
//! only forbid constant folding.
//!
//! The unproven-inner sample is the control that gives the small-inner one its
//! meaning: a pass that never stamped the directive would pass the second
//! assertion and fail the first. Both read the property the branches of `main`
//! carry, so a loop in linked stdlib code cannot answer for the sample's.

use axle_common::abi::loop_hints::UNROLL_DISABLE;

use axle_codegen::OptLevel;

use super::support::{loop_properties_in, raw_ir_at};

const UNPROVEN_INNER: &str =
    "tests/samples/compile_pass/optimize/loop_hint_nested_unproven_inner_disables_unroll.axle";
const SMALL_INNER: &str =
    "tests/samples/compile_pass/optimize/loop_hint_nested_small_inner_keeps_unroll.axle";

/// The tag-only property node an unroll cap is.
fn unroll_cap() -> String {
    format!("!{{!\"{UNROLL_DISABLE}\"}}")
}

/// A data-dependent inner loop keeps the cap on its small-trip outer loop.
#[test]
fn test_loop_hint_audit_unroll_is_capped_over_an_unproven_inner_loop() {
    let ir = raw_ir_at(UNPROVEN_INNER, OptLevel::O2);
    let properties = loop_properties_in(&ir, "@main");

    assert!(
        properties.contains(&unroll_cap()),
        "a small-trip loop over an unproven inner loop must carry {}; the loops of main carry {properties:?}:\n{ir}",
        unroll_cap()
    );
}

/// A proven-small inner loop leaves the outer loop's unroll to the back end.
#[test]
fn test_loop_hint_audit_unroll_is_left_alone_over_a_small_inner_loop() {
    let ir = raw_ir_at(SMALL_INNER, OptLevel::O2);
    let properties = loop_properties_in(&ir, "@main");

    assert!(
        !properties.contains(&unroll_cap()),
        "a small-trip loop over a small inner loop must not carry {}; the loops of main carry {properties:?}:\n{ir}",
        unroll_cap()
    );
}
