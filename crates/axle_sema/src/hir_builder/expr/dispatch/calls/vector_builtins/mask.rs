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

use super::{make_vec_call, LowerCtx, SemanticError};
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirType, VectorOp, VectorShape};

/// Widest lane count `movemask` can represent: one bit per lane packed
/// into the result `i32`. A vector with more lanes has no valid mask.
const MOVEMASK_MAX_LANES: u32 = 32;

pub(super) fn build_movemask(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let op = VectorOp::Movemask;
    // Integer lanes only: codegen packs lane MSBs via `icmp slt v, 0`
    // with no float-lane sign-bit bitcast. Mirror `build_fma`'s E0718
    // guard so a float-lane receiver is a typed diagnostic rather than
    // a codegen invariant trip; the lane-kind code (E0718) is shared
    // with Fma, reframed as "integer-only".
    if shape.elem.is_float() {
        ctx.err(SemanticError::vector_op_requires_float(
            &shape.name(),
            op.method_name(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::I32);
    }
    // The result packs one bit per lane into the low `lanes` bits of an
    // `i32`. Above 32 lanes the mask cannot fit, and codegen's `zext` of
    // the `i<lanes>` bitcast into `i32` would be an invalid widen
    // (`i64 -> i32` is a truncation). Reject the over-wide shape here so
    // the breach is a typed diagnostic, not a codegen invariant trip.
    if shape.lanes > MOVEMASK_MAX_LANES {
        ctx.err(SemanticError::movemask_lanes_exceed_i32(
            &shape.name(),
            shape.lanes,
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::I32);
    }
    if args.len() != 1 {
        ctx.err(SemanticError::vector_method_arity(
            &shape.name(),
            op.method_name(),
            1,
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::I32);
    }
    let arg = crate::hir_builder::expr::convert_expression(ctx, &args[0]);
    if !shape.matches_vec(&arg.ty) {
        ctx.err(SemanticError::vector_method_arg_type(
            &shape.name(),
            op.method_name(),
            &shape.name(),
            &ctx.pretty_type(&arg.ty),
            span,
        ));
    }
    make_vec_call(ctx, shape, op, vec![arg], span)
}

#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use crate::{analyze_with_opts, AnalyzeOptions};
    use axle_lexer::tokenize;
    use axle_parser::parse;

    /// `f32x8.movemask(v)` must be rejected: codegen has no float-lane
    /// MSB pack, so sema stops it with the integer-only (E0718)
    /// diagnostic before it can trip the codegen invariant.
    #[test]
    fn test_build_movemask_float_lanes_rejected_e0718() {
        let src = "fn main() : void { \
                       let v : f32x8 = f32x8.splat(0.0); \
                       let m : i32 = f32x8.movemask(v); \
                   }";
        let tokens = tokenize(src).expect("test fixture must tokenize");
        let program = parse(tokens).expect("test fixture must parse");
        let result = analyze_with_opts(&program, AnalyzeOptions::default());
        let errors = result.expect_err("f32x8.movemask(v) must be rejected");
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0718),
            "expected E0718 (integer-only), got {errors:?}"
        );
    }

    /// `i8x64.movemask(v)` must be rejected: 64 lanes cannot pack into
    /// the result `i32`, so sema stops it with E0727 before codegen
    /// emits an invalid `zext` to `i32`.
    #[test]
    fn test_build_movemask_over_wide_lanes_rejected_e0727() {
        let src = "fn main() : void { \
                       let v : i8x64 = i8x64.splat(0); \
                       let m : i32 = i8x64.movemask(v); \
                   }";
        let tokens = tokenize(src).expect("test fixture must tokenize");
        let program = parse(tokens).expect("test fixture must parse");
        let result = analyze_with_opts(&program, AnalyzeOptions::default());
        let errors = result.expect_err("i8x64.movemask(v) must be rejected");
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0727),
            "expected E0727 (lanes > 32), got {errors:?}"
        );
    }
}
