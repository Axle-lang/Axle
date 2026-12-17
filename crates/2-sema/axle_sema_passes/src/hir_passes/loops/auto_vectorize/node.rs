//! The HIR node constructors the vectorised rewrite is built out of.
//!
//! One responsibility: mint a single `HirExpr` or `HirStmt` off the shared
//! `NodeIdAllocator`, with the type the rewrite intends. No decision is taken
//! here — the loop shapes live in [`super::leave`], which reaches for these
//! builders so a `Vec`-typed `ArithBinary` or a `VectorBuiltin` call has exactly
//! one spelling in the pass.

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::{ArithOp, BitOp, CmpOp, UnaryOp};
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::vector::{VectorOp, VectorShape};
use axle_hir_core::verdict::{ArithOverflow, OverflowSafety};

use axle_common::Mutability;
use axle_hir::build::NodeBuilder;
use axle_hir::expr::{
    HirArithBinary, HirAssignExpr, HirBitBinary, HirCallExpr, HirCallTarget, HirCmpBinary, HirExpr,
    HirExprKind, HirLValue, HirUnaryExpr,
};
use axle_hir::program::HirLocal;
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};

use crate::hir_passes::loops::auto_vectorize::Vectorizer;

/// Source name given to a synthesised vector-loop local (induction, accumulator
/// or temporary).
pub(super) const AUTOVEC_IV_NAME: &str = "autovec.iv";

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
        // Lanes wrap. The vectoriser only rebuilds a user operation that
        // wraps or is proven in range.
        let wrapping = OverflowSafety::of(ArithOverflow::Wrapping);
        self.arith_exact(op, lhs, rhs, ty, span, wrapping)
    }

    /// [`Self::arith`] carrying the overflow claim the plan proved for the
    /// operation. The claim is the engine's; codegen reads it as `nsw` / `nuw`.
    pub(super) fn arith_exact(
        &mut self,
        op: ArithOp,
        lhs: HirExpr,
        rhs: HirExpr,
        ty: &HirType,
        span: Span,
        exactness: OverflowSafety,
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
                exactness,
            }),
        )
    }

    /// A scalar-or-vector `BitBinary` node of type `ty` (the codegen bit path
    /// lowers a `Vec`-typed result lane-wise).
    pub(super) fn bit(
        &mut self,
        op: BitOp,
        lhs: HirExpr,
        rhs: HirExpr,
        ty: &HirType,
        span: Span,
    ) -> HirExpr {
        self.build_expr(
            span,
            ty.clone(),
            HirExprKind::BitBinary(HirBitBinary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                signedness: ScalarSignedness::default(),
            }),
        )
    }

    /// `-operand` on every lane: the sign bit flipped on a float lane (`-0.0`
    /// stays distinct from `+0.0`), wrapping on an integer one. A subtraction
    /// from zero would answer `+0.0` for a `+0.0` lane.
    pub(super) fn negate(&mut self, operand: HirExpr, ty: &HirType, span: Span) -> HirExpr {
        self.build_expr(
            span,
            ty.clone(),
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::Neg,
                operand: Box::new(operand),
                exactness: OverflowSafety::of(ArithOverflow::Wrapping),
            }),
        )
    }

    /// `~operand`, every bit of every lane flipped.
    pub(super) fn bit_not(&mut self, operand: HirExpr, ty: &HirType, span: Span) -> HirExpr {
        self.build_expr(
            span,
            ty.clone(),
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::BitNot,
                operand: Box::new(operand),
                exactness: OverflowSafety::of(ArithOverflow::Wrapping),
            }),
        )
    }

    /// A scalar comparison over operands of type `operand_ty`.
    pub(super) fn compare(
        &mut self,
        op: CmpOp,
        lhs: HirExpr,
        rhs: HirExpr,
        operand_ty: &HirType,
        span: Span,
    ) -> HirExpr {
        self.build_expr(
            span,
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: operand_ty.clone(),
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

    /// `id = value;` as a statement.
    pub(super) fn assign_statement(&mut self, id: LocalId, value: HirExpr, span: Span) -> HirStmt {
        let assign = self.assign_local(id, value, span);
        HirStmt::new(HirStmtKind::Expression(assign), span)
    }

    /// `let id : ty = init;` binding a synthesised local.
    pub(super) fn declare(
        &mut self,
        id: LocalId,
        ty: &HirType,
        init: HirExpr,
        span: Span,
    ) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: id,
                name: AUTOVEC_IV_NAME.to_string(),
                ty: ty.clone(),
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            span,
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

    /// Register a fresh `Alloca`-backed local of type `ty` and return its id.
    ///
    /// A `LocalId` is resolved by value, not position, and the table has holes —
    /// a `for-of` induction holds an id but no `HirLocal` — so the seed is the
    /// function's id counter, never `max(locals) + 1`, which would alias one.
    /// `None` when the `u32` id space is exhausted: checked rather than wrapped,
    /// so a fresh id can never alias another.
    pub(super) fn fresh_local(&mut self, ty: &HirType, span: Span) -> Option<LocalId> {
        let id = self.fresh_local_id()?;
        self.locals.push(HirLocal {
            id,
            name: AUTOVEC_IV_NAME.to_string(),
            ty: ty.clone(),
            span,
            ..HirLocal::default()
        });
        Some(id)
    }
}
