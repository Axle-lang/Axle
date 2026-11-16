//! IR-text guard: an inclusive range loop's latch follows what sema proved
//! about its bound.
//!
//! The wrap test closes a loop whose last step leaves the counter type, which
//! only a bound equal to the type's last value can do. A literal below it makes
//! the test dead weight on every iteration; sema's stamp is what lets the latch
//! drop it, and a stamp codegen never reads leaves a loop that is merely slower,
//! which no run catches. The pair per assertion is the point: the run-time bound
//! must keep the guard, or the first assertion would pass on a pipeline that
//! never emitted one.

use axle_codegen::OptLevel;

use super::support::{function_body, raw_ir_at};

const SAMPLE: &str =
    "tests/samples/compile_pass/loops/inclusive_range_latch_guard_follows_bound.axle";

/// The wrap compare's name in the emitted IR.
const WRAP_COMPARE: &str = "loop.i.wrap";

#[test]
fn test_inclusive_range_with_literal_bound_has_no_wrap_compare() {
    let ir = raw_ir_at(SAMPLE, OptLevel::O1);
    let body = function_body(&ir, "literalBound");
    assert!(
        !body.contains(WRAP_COMPARE),
        "a literal bound below the type's last value needs no wrap guard:\n{body}"
    );
}

#[test]
fn test_inclusive_range_with_runtime_bound_keeps_the_wrap_compare() {
    let ir = raw_ir_at(SAMPLE, OptLevel::O1);
    let body = function_body(&ir, "runtimeBound");
    assert!(
        body.contains(WRAP_COMPARE),
        "a bound known only at run time may be the type's last value:\n{body}"
    );
}
