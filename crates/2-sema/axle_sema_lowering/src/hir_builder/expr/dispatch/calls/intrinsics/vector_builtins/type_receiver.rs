//! The type-name receiver form — `f32x8::splat(0.0)`, `f32x8::load(buf, i)`,
//! `f32x4::select(mask, a, b)`, `i16x16::convert(v)`: the ops that fabricate a
//! vector, or blend into one, name the shape they produce on the receiver.
//!
//! Every op that acts on an existing vector is refused here with E0714 and
//! spelled on the value instead; the one canonical surface for those is
//! [`super::dispatch_vec_instance`].

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::{VectorOp, VectorShape};

use axle_ast::expression::Expression as AstExpression;
use axle_hir::expr::HirExpr;

use super::arguments::helpers::internal_dispatch_invariant;
use super::{blend, convert, memory, splat, LowerCtx, SemanticError};

/// `shape.method(args)` for a type-name receiver.
pub(super) fn dispatch_method(
    ctx: &mut LowerCtx,
    shape: VectorShape,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    if let Some(conversion) = convert::Conversion::named(method) {
        return convert::build_conversion(ctx, shape, conversion, args, span);
    }

    // Resolve `method` → `VectorOp` via the centralised mapping.
    let Some(op) = VectorOp::from_method_name(method) else {
        ctx.err(SemanticError::vector_method_unknown(
            &shape.name(),
            method,
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Error);
    };

    match op {
        // Producers fabricate a vector, so the receiver is genuinely
        // the type name (`f32x8::splat(0.0)`, `f32x8::load(buf, i)`).
        VectorOp::Splat => splat::build_splat(ctx, shape, args, span),
        VectorOp::Load => memory::build_load(ctx, shape, args, span),
        // `select`'s receiver is conceptually the mask (an integer
        // shape), not the value shape, so it keeps the type-name form
        // (`f32x4::select(mask, a, b)`).
        VectorOp::Select => blend::build_select(ctx, shape, args, span),
        // Every op that acts on an existing vector is an instance method: `v.sum()`,
        // `a.fma(b, c)`, `a.eq(b)`, `v.movemask()`, `v.store(buf, i)`, … The type-name
        // spelling is rejected so the value receiver stays the single canonical surface.
        VectorOp::Fma
        | VectorOp::Store
        | VectorOp::Sum
        | VectorOp::Max
        | VectorOp::Min
        | VectorOp::Shuffle
        | VectorOp::Eq
        | VectorOp::Lt
        | VectorOp::Gt
        | VectorOp::Movemask
        | VectorOp::Extract
        | VectorOp::Insert
        | VectorOp::LaneMin
        | VectorOp::LaneMax
        | VectorOp::Abs
        | VectorOp::AddSaturating
        | VectorOp::SubSaturating
        | VectorOp::MulHigh
        | VectorOp::DotPairs
        | VectorOp::LeadingZeros
        | VectorOp::PopCount
        | VectorOp::StoreCompressed
        | VectorOp::Sqrt
        | VectorOp::Floor
        | VectorOp::Ceil
        | VectorOp::Trunc
        | VectorOp::Round => {
            ctx.err(SemanticError::vector_op_needs_instance_receiver(
                &shape.name(),
                method,
                span,
            ));
            ctx.walk_args_for_errors(args);
            ctx.make_error(span, op.result_type(shape))
        }
        // Two ops have no method form, so `VectorOp::from_method_name` never yields them and reaching
        // here means that invariant broke: `LiteralConstruct` is the bare `f32x8(…)` ctor
        // from `try_vector_construct`, and `EqMovemask` the fused pair `hir_passes::peephole`
        // builds from a lowered `Eq` + `Movemask`. Surface an internal diagnostic, not an abort.
        VectorOp::LiteralConstruct => {
            ctx.err(SemanticError::vector_op_has_no_method_form(
                "LiteralConstruct",
                "try_vector_construct",
                span,
            ));
            ctx.walk_args_for_errors(args);
            ctx.make_error(span, HirType::Error)
        }
        VectorOp::EqMovemask => {
            ctx.err(SemanticError::vector_op_has_no_method_form(
                "EqMovemask",
                "hir_passes::peephole",
                span,
            ));
            ctx.walk_args_for_errors(args);
            ctx.make_error(span, HirType::Error)
        }
        // Built by `convert::build_conversion` and `shuffle::build_shuffle`
        // from their method names, never by `VectorOp::from_method_name`.
        VectorOp::Convert { .. }
        | VectorOp::Saturate { .. }
        | VectorOp::Reinterpret { .. }
        | VectorOp::Permute { .. }
        | VectorOp::Gather
        | VectorOp::GatherAddresses
        | VectorOp::LoadInterleaved { .. } => {
            internal_dispatch_invariant(ctx, shape, op, span);
            ctx.walk_args_for_errors(args);
            ctx.make_error(span, HirType::Error)
        }
    }
}
