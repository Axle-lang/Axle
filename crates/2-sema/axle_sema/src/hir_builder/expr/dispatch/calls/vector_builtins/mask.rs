//! `Tx<L>.movemask(v)` — pack each lane's MSB into the low `lanes`
//! bits of an `i32`.
//!
//! Single vector operand of `Vec<elem, lanes>`; produces `i32`.
//! Integer lanes only: a float lane needs a sign-bit bitcast that
//! codegen's MSB pack does not perform, so a float-lane receiver is
//! rejected here with E0718 — the float/integer lane-kind code Fma
//! also raises, reframed as "integer-only". Stopping it in sema keeps
//! the breach a typed diagnostic instead of a codegen invariant trip.
//!
//! Codegen lowers via `icmp slt v, 0` + bitcast to `i<lanes>` + zext
//! to `i32` — see `axle_codegen::hir_codegen::vector_builtins::mask`.

use axle_diagnostics::Span;
use axle_hir::{VectorOp, VectorShape};

use super::{LowerCtx, SemanticError};

/// Widest lane count `movemask` can represent: one bit per lane packed
/// into the result `i32`. A vector with more lanes has no valid mask.
const MOVEMASK_MAX_LANES: u32 = 32;

/// Validate the receiver shape of `v.movemask()` — integer lanes only,
/// at most 32 of them. Returns `true` when admissible; otherwise emits
/// the matching diagnostic and returns `false` so the instance
/// dispatcher recovers with an `i32`-typed error node.
///
/// Both checks stop a breach in sema rather than letting it trip a
/// codegen invariant: float lanes have no MSB sign-bit pack
/// (`icmp slt v, 0` needs an integer lane), and above 32 lanes the
/// `i<lanes>` bitcast cannot `zext` into the result `i32`.
pub(super) fn check_movemask_shape(ctx: &mut LowerCtx, shape: VectorShape, span: Span) -> bool {
    let op = VectorOp::Movemask;
    if shape.elem.is_float() {
        // `movemask` packs each lane's sign bit; a float lane has no
        // integer MSB, so the integer-only variant of E0718 applies.
        ctx.err(SemanticError::vector_op_requires_integer(
            &shape.name(),
            op.method_name(),
            span,
        ));
        return false;
    }
    if shape.lanes > MOVEMASK_MAX_LANES {
        ctx.err(SemanticError::movemask_lanes_exceed_i32(
            &shape.name(),
            shape.lanes,
            span,
        ));
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use axle_lexer::tokenize;
    use axle_parser::parse;

    use crate::error::ErrorCode;
    use crate::{analyze_with_opts, AnalyzeOptions};

    /// `v.movemask()` on a float-lane vector must be rejected: codegen
    /// has no float-lane MSB pack, so sema stops it with the
    /// integer-only (E0718) diagnostic before it can trip the codegen
    /// invariant.
    #[test]
    fn test_movemask_float_lanes_rejected_e0718() {
        let src = "fn main() : void { \
                       let v : f32x8 = f32x8.splat(0.0); \
                       let m : i32 = v.movemask(); \
                   }";
        let tokens = tokenize(src).expect("test fixture must tokenize");
        let program = parse(tokens).expect("test fixture must parse");
        let result = analyze_with_opts(&program, AnalyzeOptions::default());
        let errors = result.expect_err("v.movemask() on f32x8 must be rejected");
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0718),
            "expected E0718 (integer-only), got {errors:?}"
        );
    }

    /// `v.movemask()` on a 64-lane vector must be rejected: 64 lanes
    /// cannot pack into the result `i32`, so sema stops it with E0727
    /// before codegen emits an invalid `zext` to `i32`.
    #[test]
    fn test_movemask_over_wide_lanes_rejected_e0727() {
        let src = "fn main() : void { \
                       let v : i8x64 = i8x64.splat(0); \
                       let m : i32 = v.movemask(); \
                   }";
        let tokens = tokenize(src).expect("test fixture must tokenize");
        let program = parse(tokens).expect("test fixture must parse");
        let result = analyze_with_opts(&program, AnalyzeOptions::default());
        let errors = result.expect_err("v.movemask() on i8x64 must be rejected");
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0727),
            "expected E0727 (lanes > 32), got {errors:?}"
        );
    }
}
