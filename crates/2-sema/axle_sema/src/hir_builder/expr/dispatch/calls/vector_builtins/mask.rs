//! `v.movemask()` — pack each lane's MSB into the low `lanes` bits of the
//! shape's mask word: an `i32`, or an `i64` above 32 lanes
//! ([`axle_hir::VectorShape::mask_word_bits`], which the result type and
//! codegen both read).
//!
//! Integer lanes only: a float lane needs a sign-bit bitcast that
//! codegen's MSB pack does not perform, so a float-lane receiver is
//! rejected here with E0718 — the float/integer lane-kind code Fma
//! also raises, reframed as "integer-only". Stopping it in sema keeps
//! the breach a typed diagnostic instead of a codegen invariant trip.
//!
//! Codegen lowers via `icmp slt v, 0` + bitcast to `i<lanes>` + zext
//! to the mask word — see `axle_codegen::hir_codegen::vector_builtins::mask`.

use axle_diagnostics::Span;
use axle_hir::{HirExpr, VectorOp, VectorShape};

use super::helpers::{expect_arity, rec_err};
use super::{make_vec_call, LowerCtx, SemanticError};

/// `v.movemask()` — the receiver alone, on integer lanes. A refusal recovers
/// with a node of the mask word's type, so a 64-lane receiver's error still
/// reads as the `i64` it would have produced.
pub(super) fn build_movemask(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    recv: HirExpr,
    extra: Vec<HirExpr>,
    span: Span,
) -> HirExpr {
    let op = VectorOp::Movemask;
    if !expect_arity(ctx, shape, op, &extra, 0, span) || !check_movemask_shape(ctx, shape, span) {
        return rec_err(ctx, shape, op, span);
    }
    make_vec_call(ctx, shape, op, vec![recv], span)
}

/// Validate the receiver shape of `v.movemask()` — integer lanes only.
/// Returns `true` when admissible; otherwise emits the diagnostic and
/// returns `false` so the instance dispatcher recovers with an error node.
///
/// No lane count is refused: the widest shape, `u8x64`, fills the `i64`
/// mask word exactly.
fn check_movemask_shape(ctx: &mut LowerCtx, shape: VectorShape, span: Span) -> bool {
    if shape.elem.is_float() {
        ctx.err(SemanticError::vector_op_requires_integer(
            &shape.name(),
            VectorOp::Movemask.method_name(),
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

    /// `v.movemask()` on a 64-lane vector packs into an `i64`: every lane
    /// has its bit, and a program that types the result `i64` is accepted.
    #[test]
    fn test_movemask_sixty_four_lanes_packs_into_i64() {
        let src = "fn main() : void { \
                       let v : i8x64 = i8x64.splat(0); \
                       let m : i64 = v.movemask(); \
                   }";
        let tokens = tokenize(src).expect("test fixture must tokenize");
        let program = parse(tokens).expect("test fixture must parse");
        let result = analyze_with_opts(&program, AnalyzeOptions::default());
        assert!(
            result.is_ok(),
            "a 64-lane movemask typed `i64` must be accepted: {:?}",
            result.err()
        );
    }
}
