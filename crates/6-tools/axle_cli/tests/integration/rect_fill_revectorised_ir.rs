//! IR-text guard: a rectangle fill's unit-stride run is vectorised at `-O3`
//! alone.
//!
//! The inner run stores a constant through a 64-bit index into a raw plane. The
//! `-O3` spec leaves it scalar, because its unit stride is only provable after
//! the spec's own vectoriser slot; the vectoriser the level re-runs afterwards
//! turns it into a vector body. `-O2` takes the spec as the whole request, so it
//! is the control: the same module stays scalar there.

use axle_codegen::OptLevel;

use super::support::{function_body, ir_at};

const SAMPLE: &str = "tests/samples/compile_pass/optimization/rect_fill_revectorised.axle";

fn vector_bodies_in_fill(level: OptLevel) -> usize {
    let ir = ir_at(SAMPLE, level);
    function_body(&ir, "fillRect")
        .matches("vector.body")
        .count()
}

#[test]
fn the_fill_run_is_vectorised_at_o3() {
    assert!(
        vector_bodies_in_fill(OptLevel::O3) > 0,
        "-O3 re-runs the loop vectoriser after its spec, so the run has a vector body"
    );
}

#[test]
fn the_fill_run_stays_scalar_at_o2() {
    assert_eq!(
        vector_bodies_in_fill(OptLevel::O2),
        0,
        "-O2 runs the spec alone: the tail is -O3's"
    );
}
