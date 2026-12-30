//! Lane conversions — `T::convert(v)`, `T::saturate(v)`, `T::reinterpret(v)`.
//!
//! The receiver is the **destination** type name and the argument the vector
//! converted, so the three are type-name forms like `splat`. The HIR call is
//! built on the *operand* shape with the destination carried by the op
//! (`Convert { to }`, `Saturate { to }`, `Reinterpret { to }`), which keeps the
//! result type a function of `(shape, op)` — see [`axle_hir_core::vector::VectorOp`].
//!
//! Each conversion states the one width relation it rests on, and refuses the
//! others: `convert` keeps the lane count, `saturate` keeps it and narrows the
//! lane, `reinterpret` keeps every bit.
//!
//! `convert` is the scalar `as`, lane by lane, between any two lane kinds: an
//! integer to a float rounds to nearest, a float to an integer truncates
//! toward zero and saturates (`NaN` answers `0`), `f32` and `f64` widen and
//! narrow. `saturate` clamps an integer into a narrower one, so it is defined
//! on integer lanes only.

use axle_diagnostics::Span;
use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};

use axle_ast::expression::Expression as AstExpression;
use axle_hir::expr::HirExpr;

use super::{make_vec_call, LowerCtx, SemanticError};
use crate::hir_builder::expr;

/// The three conversions, keyed by their method name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Conversion {
    Convert,
    Saturate,
    Reinterpret,
}

impl Conversion {
    /// The conversion `method` names, if it names one.
    pub(super) fn named(method: &str) -> Option<Self> {
        [
            Conversion::Convert,
            Conversion::Saturate,
            Conversion::Reinterpret,
        ]
        .into_iter()
        .find(|c| c.method_name() == method)
    }

    /// The spelling [`VectorOp::method_name`] gives the op this builds — read
    /// from it, not restated: the target shape carried in the op does not
    /// bear on its name, so any shape asks the question.
    fn method_name(self) -> &'static str {
        self.op_to(VectorShape::new(VectorElem::I32, 4))
            .method_name()
    }

    fn op_to(self, to: VectorShape) -> VectorOp {
        match self {
            Conversion::Convert => VectorOp::Convert { to: to.elem },
            Conversion::Saturate => VectorOp::Saturate { to: to.elem },
            Conversion::Reinterpret => VectorOp::Reinterpret { to },
        }
    }
}

/// `to.method(v)` for the conversion `conv`: validates the width relation and
/// builds the call on `v`'s shape.
pub(super) fn build_conversion(
    ctx: &mut LowerCtx,
    to: VectorShape,
    conv: Conversion,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let method = conv.method_name();

    if args.len() != 1 {
        ctx.err(SemanticError::vector_method_arity(
            &to.name(),
            method,
            1,
            args.len(),
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, to.vec());
    }

    let [arg] = args else {
        return ctx.make_error(span, to.vec());
    };

    let arg = expr::convert_expression(ctx, arg);
    let Some(from) = VectorShape::from_vec_type(&arg.ty) else {
        ctx.err(SemanticError::vector_method_arg_type(
            &to.name(),
            method,
            "a vector",
            &ctx.pretty_type(&arg.ty),
            span,
        ));
        return ctx.make_error(span, to.vec());
    };

    if !admissible(ctx, from, to, conv, span) {
        return ctx.make_error(span, to.vec());
    }
    make_vec_call(ctx, from, conv.op_to(to), vec![arg], span)
}

/// `true` when converting `from` into `to` by `conv` is defined; otherwise
/// reports why and answers `false`.
fn admissible(
    ctx: &mut LowerCtx,
    from: VectorShape,
    to: VectorShape,
    conv: Conversion,
    span: Span,
) -> bool {
    let method = conv.method_name();

    if conv == Conversion::Reinterpret {
        let (from_bits, to_bits) = (from.bits(), to.bits());
        if from_bits.is_some() && from_bits == to_bits {
            return true;
        }
        ctx.err(SemanticError::vector_reinterpret_width(
            &to.name(),
            &from.name(),
            from_bits.unwrap_or_default(),
            to_bits.unwrap_or_default(),
            span,
        ));
        return false;
    }

    for side in [from, to] {
        if conv == Conversion::Saturate && side.elem.is_float() {
            ctx.err(SemanticError::vector_lane_op_requires_integer(
                &side.name(),
                method,
                span,
            ));
            return false;
        }
    }

    if from.lanes != to.lanes {
        ctx.err(SemanticError::vector_convert_lane_count(
            &to.name(),
            method,
            &from.name(),
            from.lanes,
            to.lanes,
            span,
        ));
        return false;
    }

    if conv == Conversion::Saturate && from.elem.bits() <= to.elem.bits() {
        ctx.err(SemanticError::vector_saturate_not_narrowing(
            &to.name(),
            &from.name(),
            span,
        ));
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use axle_hir_core::vector::VectorElem;

    use super::*;

    /// The dispatcher finds a conversion by the name its op answers to, so the
    /// two spellings are one: a drift would route a method to nothing.
    #[test]
    fn test_conversion_named_by_the_op_it_builds() {
        let shape = VectorShape::new(VectorElem::I32, 8);
        for conv in [
            Conversion::Convert,
            Conversion::Saturate,
            Conversion::Reinterpret,
        ] {
            let name = conv.op_to(shape).method_name();
            assert_eq!(conv.method_name(), name);
            assert_eq!(Conversion::named(name), Some(conv));
        }
    }
}
