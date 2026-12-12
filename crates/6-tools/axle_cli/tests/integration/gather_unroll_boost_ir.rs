//! The raised unroll factor reaches only the loops it pays on.
//!
//! `hir_analyses::loop_unroll` stamps `Boost(RANDOM_ACCESS_UNROLL_FACTOR)` on a
//! gather loop, and codegen turns the stamp into `llvm.loop.unroll.count` on the
//! back-edge. The metadata on the loops of `main` is the whole observable
//! difference between a loop that was copied eight times and one that was not.
//!
//! The two halves differ only by the size of the loop body, so the small loop
//! is what makes the large one mean something: a pass that never boosted would
//! pass the second assertion and fail the first. Both read the property the
//! branches of `main` carry, with its value: any other loop in the module —
//! linked stdlib bodies included — holds metadata of its own.

use axle_common::abi::loop_hints::UNROLL_COUNT;
use axle_common::limits::RANDOM_ACCESS_UNROLL_FACTOR;

use axle_codegen::OptLevel;

use super::support::{loop_properties_in, raw_ir_at};

const SMALL: &str = "tests/samples/compile_pass/optimize/gather_small_loop_keeps_unroll_boost.axle";
const LARGE: &str =
    "tests/samples/compile_pass/optimize/gather_large_body_loop_skips_unroll_boost.axle";
const NEST: &str =
    "tests/samples/compile_pass/optimize/gather_nest_boosts_only_the_innermost_loop.axle";

/// The property node a boosted loop carries.
fn boosted_count() -> String {
    format!("!{{!\"{UNROLL_COUNT}\", i32 {RANDOM_ACCESS_UNROLL_FACTOR}}}")
}

/// A short histogram loop keeps the raised factor.
#[test]
fn test_gather_unroll_boost_is_kept_on_a_small_gather_loop() {
    let ir = raw_ir_at(SMALL, OptLevel::O1);
    let properties = loop_properties_in(&ir, "@main");

    assert!(
        properties.contains(&boosted_count()),
        "a small scattered-read loop in main must carry {}; its loops carry {properties:?}:\n{ir}",
        boosted_count()
    );
}

/// The same scattered reads in a large body get no raised factor.
#[test]
fn test_gather_unroll_boost_is_withheld_from_a_large_body_loop() {
    let ir = raw_ir_at(LARGE, OptLevel::O1);
    let properties = loop_properties_in(&ir, "@main");

    assert!(
        !properties.contains(&boosted_count()),
        "a large-body loop must not carry {}; the loops of main carry {properties:?}:\n{ir}",
        boosted_count()
    );
}

/// In a nest, the raised factor stays on the loop that holds the read directly.
/// A second boosted loop would be the outer one, whose copies each carry a whole
/// inner loop.
#[test]
fn test_gather_unroll_boost_stays_on_the_innermost_loop_of_a_nest() {
    let ir = raw_ir_at(NEST, OptLevel::O1);
    let properties = loop_properties_in(&ir, "@main");
    let boosted = properties
        .iter()
        .filter(|property| **property == boosted_count())
        .count();

    assert_eq!(
        boosted,
        1,
        "exactly the inner loop of the nest must carry {}; the loops of main carry {properties:?}:
{ir}",
        boosted_count()
    );
}
