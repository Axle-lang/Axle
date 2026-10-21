//! IR-text guard: a remainder by `2^k - 1` on a dividend `range` proved inside
//! the fold's exact window is the fold, not a remainder instruction.
//!
//! The Park-Miller step `(seed * 48271) % 2147483647` lowers to a widening
//! multiply by a reciprocal when it stays a remainder, and that latency sits on
//! the serial chain of every draw. Sema writes it as a mask, a shift, an add and
//! one conditional subtract.
//!
//! Read on the **raw** module: this is a claim about what sema handed codegen,
//! before any LLVM pass could rewrite the constant remainder itself. The control
//! half matters as much as the first: the same constant applied to a parameter
//! nothing bounds keeps its remainder, so a pass that folded every `% M` would
//! fail it.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const FOLDED_SAMPLE: &str = "tests/samples/compile_pass/optimize/mersenne_modulo_folds.axle";
const CONTROL_SAMPLE: &str =
    "tests/samples/compile_pass/optimize/mersenne_modulo_unproven_keeps_remainder.axle";

/// The divisor both samples reduce by, as it is spelled in the IR.
const MERSENNE_DIVISOR: &str = "2147483647";

fn raw_ir(sample: &str) -> String {
    let path = workspace_root().join(sample);
    emit_ir_raw(&path, OptLevel::O1).unwrap_or_else(|e| panic!("emit {sample}: {e}"))
}

/// Instructions that reduce by the Mersenne divisor: a remainder instruction
/// naming it, or the multiply-by-reciprocal sequence codegen lowers a constant
/// signed remainder to.
fn reductions_by_the_divisor(ir: &str) -> Vec<&str> {
    ir.lines()
        .map(str::trim)
        .filter(|line| {
            let remainder = (line.contains(" = urem ") || line.contains(" = srem "))
                && line.contains(MERSENNE_DIVISOR);
            remainder || line.contains("magic.mulhi")
        })
        .collect()
}

/// A remainder whose dividend `range` bounded no longer reaches codegen as one.
#[test]
fn test_proven_mersenne_remainder_leaves_no_reduction_by_the_divisor() {
    let ir = raw_ir(FOLDED_SAMPLE);
    let reductions = reductions_by_the_divisor(&ir);
    assert!(
        reductions.is_empty(),
        "`(seed * 48271) % 2147483647` with `seed` proven in [0, 2^31 - 2] must be the \
         mask-shift-subtract fold: {reductions:?}\n{ir}"
    );
}

/// The fold is present: the high part of the dividend is isolated by a logical
/// shift of the Mersenne exponent, which nothing else in the sample emits.
#[test]
fn test_proven_mersenne_remainder_is_written_as_a_logical_shift_and_a_mask() {
    let ir = raw_ir(FOLDED_SAMPLE);
    let shifted = ir
        .lines()
        .any(|l| l.contains(" = lshr ") && l.contains(", 31"));
    let masked = ir
        .lines()
        .any(|l| l.contains(" = and ") && l.contains(MERSENNE_DIVISOR));
    assert!(
        shifted && masked,
        "the fold needs `x >>> 31` and `x & 2147483647`:\n{ir}"
    );
}

/// The control: an unbounded, possibly negative operand keeps its remainder.
#[test]
fn test_unproven_mersenne_remainder_keeps_its_reduction() {
    let ir = raw_ir(CONTROL_SAMPLE);
    assert!(
        !reductions_by_the_divisor(&ir).is_empty(),
        "`x % 2147483647` on a parameter nothing bounds is outside the fold's window and \
         must stay a remainder:\n{ir}"
    );
}
