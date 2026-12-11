//! The HIR node constructors the vectorised rewrite is built out of.
//!
//! One responsibility: mint a single `HirExpr` off the shared
//! `NodeIdAllocator`, with the type the rewrite intends. No decision is
//! taken here — the loop shapes live in [`super::emit`] (element-wise
//! store) and [`super::reduce`] (accumulator reduction), and both reach
//! for the same builders so a `Vec`-typed `ArithBinary` or a
//! `VectorBuiltin` call has exactly one spelling in the pass.

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::ArithOp;
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::vector::{VectorOp, VectorShape};
use axle_hir_core::verdict::{ArithOverflow, OverflowSafety};

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{
    HirArithBinary, HirAssignExpr, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue,
};

use crate::hir_passes::loops::auto_vectorize::Vectorizer;

impl Vectorizer<'_> {
    /// `splat(scalar)` — the loop-invariant scalar broadcast to every lane.
    pub(super) fn splat(&mut self, scalar: &HirExpr, shape: VectorShape) -> HirExpr {
        self.vector_call(shape, VectorOp::Splat, vec![scalar.clone()], scalar.span)
    }

    /// A `HirCallTarget::VectorBuiltin` call node of the given shape / op,
    /// typed by the one table every builder of such a call reads.
    pub(super) fn vector_call(
        &mut self,
        shape: VectorShape,
        op: VectorOp,
        args: Vec<HirExpr>,
        span: Span,
    ) -> HirExpr {
        let ty = op.result_type(shape);
        self.build_expr(
            span,
            ty,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin { shape, op },
                args,
                callee_span: span,
                effect: Default::default(),
            }),
        )
    }

    /// A scalar-or-vector `ArithBinary` node of type `ty` (the codegen
    /// arith path treats a `Vec`-typed `unified_ty` as lane-wise).
    pub(super) fn arith(
        &mut self,
        op: ArithOp,
        lhs: HirExpr,
        rhs: HirExpr,
        ty: &HirType,
        span: Span,
    ) -> HirExpr {
        self.build_expr(
            span,
            ty.clone(),
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: ty.clone(),
                // Lanes wrap. The vectoriser only rebuilds a user operation
                // that wraps or is proven in range, and the one it synthesises
                // (a lane index) is in range by construction.
                exactness: OverflowSafety::of(ArithOverflow::Wrapping),
            }),
        )
    }

    /// `id = value` as an assignment expression (its value type is `Unit`).
    pub(super) fn assign_local(&mut self, id: LocalId, value: HirExpr, span: Span) -> HirExpr {
        self.build_expr(
            span,
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(id),
                value: Box::new(value),
            }),
        )
    }

    /// A `Local(id)` read of type `ty`.
    pub(super) fn local_ref(&mut self, id: LocalId, ty: &HirType, span: Span) -> HirExpr {
        self.build_expr(span, ty.clone(), HirExprKind::Local(id))
    }

    /// An `IntLiteral(v)` of type `ty`.
    pub(super) fn int_lit(&mut self, v: i128, ty: &HirType, span: Span) -> HirExpr {
        self.build_expr(span, ty.clone(), HirExprKind::IntLiteral(v))
    }

    /// A `FloatLiteral(v)` of type `ty` (`ty` must be `F32`/`F64` — codegen
    /// picks the LLVM float width off it, not off the payload).
    pub(super) fn float_lit(&mut self, v: f64, ty: &HirType, span: Span) -> HirExpr {
        self.build_expr(span, ty.clone(), HirExprKind::FloatLiteral(v))
    }
}
