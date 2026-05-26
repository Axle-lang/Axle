//! `Tx<L>.movemask(v)` — pack each lane's MSB into the low `lanes`
//! bits of an `i32`.
//!
//! Single vector operand of `Vec<elem, lanes>`; produces `i32`.
//! Integer lanes only at the sema layer — float lanes would need a
//! sign-bit bitcast that codegen does not currently materialise; we
//! emit E0718 (the float-only invariant code Fma uses, reframed
//! here as "integer-only") so the diagnostic stays in the existing
//! family until a float surface is wired.
//!
//! Codegen lowers via `icmp slt v, 0` + bitcast to `i<lanes>` + zext
//! to `i32` — see `axle_codegen::hir_codegen::vector_builtins::mask`.

use super::{make_vec_call, LowerCtx, SemanticError};
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirType, VectorOp, VectorShape};

pub(super) fn build_movemask(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let op = VectorOp::Movemask;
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
