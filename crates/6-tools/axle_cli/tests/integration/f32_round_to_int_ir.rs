//! IR-text guard: an `f32` rounding to an integer converts from the `f32`.
//!
//! `floorToInt` and its siblings once widened the operand to `f64` before the
//! saturating conversion. The widening is exact, so no result moved, and that is
//! why only the IR shows it: the module carried a `fpext` and an `f64`
//! conversion where the single-precision one does the same work, and a loop of
//! such conversions kept its scalar form for the wider element.

use axle_codegen::OptLevel;

use super::support::raw_ir_at;

const SAMPLE: &str =
    "tests/samples/compile_pass/optimize/f32_round_to_int_converts_in_single_precision.axle";

/// The sample holds no `f64` value, so a widening in its module is the one the
/// conversion path added.
#[test]
fn test_f32_round_to_int_module_has_no_widening() {
    let ir = raw_ir_at(SAMPLE, OptLevel::O1);
    assert!(
        !ir.contains("fpext"),
        "an `f32` rounding must not widen to `f64`:\n{ir}"
    );
}

/// The non-vacuity half: the conversion is there, at the operand's own width,
/// and the single-precision floor reaches its intrinsic rather than a call.
#[test]
fn test_f32_round_to_int_converts_at_single_precision() {
    let ir = raw_ir_at(SAMPLE, OptLevel::O1);
    assert!(
        ir.contains("@llvm.fptosi.sat.i64.f32"),
        "the conversion must read the `f32` itself:\n{ir}"
    );
    assert!(
        !ir.contains("@llvm.fptosi.sat.i64.f64"),
        "no conversion may read a widened value:\n{ir}"
    );
    assert!(
        ir.contains("@llvm.floor.f32"),
        "the single-precision floor must lower to its intrinsic:\n{ir}"
    );
}
