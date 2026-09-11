//! Vector-shape folds — the lane-wise half of the [`super`] catalogue,
//! which is otherwise entirely scalar.
//!
//! Entry: any `HirExpr` the parent dispatcher hands to [`fold`]. Exit: the
//! node is rewritten in place when a pattern matched, otherwise untouched.

use axle_hir::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, VectorOp, VectorShape};

/// `a.eq(b).movemask()` → a single [`VectorOp::EqMovemask`] node.
///
/// The pair round-trips through the lane width for nothing. `Eq` owes its
/// consumers a `-1`/`0` mask, so it `sext`s its `<lanes x i1>` up to the
/// lane type; `Movemask` accepts any integer-lane vector, so it recovers a
/// `<lanes x i1>` by re-testing the sign with `icmp slt v, 0`. Against a
/// comparison result those two steps are the identity. The fused node
/// lowers to `icmp eq` → `bitcast` → `zext` — three instructions where the
/// composition emits five, in the SwissTable probe loop that every hash
/// benchmark runs.
///
/// **Integer lanes only.** On a float shape `a.eq(b)` reports its mask in
/// the bit-equivalent integer shape (`f32xN` → `i32xN`), so the fused node
/// would have to carry the operand shape and the mask shape separately —
/// the compare is float, the pack is integer. Those pairs keep the
/// two-node form, and `EqMovemask` carries one shape that is both.
///
/// Sound because the HIR is a tree: the `Eq` node is this `Movemask`'s only
/// child, so no other reader observes the intermediate mask.
///
/// Returns whether the rewrite fired.
pub(super) fn fold(expr: &mut HirExpr) -> bool {
    let Some((shape, a, b)) = match_eq_under_movemask(expr) else {
        return false;
    };
    expr.kind = HirExprKind::Call(HirCallExpr {
        target: HirCallTarget::VectorBuiltin {
            shape,
            op: VectorOp::EqMovemask,
        },
        args: vec![a, b],
        callee_span: expr.span,
        effect: Default::default(),
    });
    true
}

/// Destructure `movemask(eq(a, b))` into `(shape, a, b)` when both nodes
/// are vector builtins of the same integer shape and each carries its
/// documented arity. Any mismatch yields `None` and the pair is left alone.
fn match_eq_under_movemask(expr: &HirExpr) -> Option<(VectorShape, HirExpr, HirExpr)> {
    let HirExprKind::Call(outer) = &expr.kind else {
        return None;
    };
    let HirCallTarget::VectorBuiltin {
        shape: mask_shape,
        op: VectorOp::Movemask,
    } = outer.target
    else {
        return None;
    };
    let [operand] = outer.args.as_slice() else {
        return None;
    };
    let HirExprKind::Call(inner) = &operand.kind else {
        return None;
    };
    let HirCallTarget::VectorBuiltin {
        shape: eq_shape,
        op: VectorOp::Eq,
    } = inner.target
    else {
        return None;
    };
    let [a, b] = inner.args.as_slice() else {
        return None;
    };
    // The two shapes agree exactly only on an integer `Eq`, where the mask
    // shape *is* the operand shape. A float `Eq` feeds its `i32xN` mask to
    // a `Movemask` of that integer shape, and the pair is refused here
    // rather than losing the operand shape the compare needs.
    if eq_shape != mask_shape || eq_shape.elem.is_float() {
        return None;
    }
    Some((eq_shape, a.clone(), b.clone()))
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{HirCallExpr, HirCallTarget, HirNodeId, HirType, LocalId, VectorElem};

    use super::*;

    fn operand(shape: VectorShape, slot: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            shape.vec(),
            HirExprKind::Local(LocalId::new(slot)),
        )
    }

    fn vec_call(shape: VectorShape, op: VectorOp, args: Vec<HirExpr>, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin { shape, op },
                args,
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        )
    }

    /// `a.eq(b).movemask()` as sema builds it: the inner `Eq` is typed with
    /// the integer-mask shape, the outer `Movemask` with `i32`.
    fn eq_then_movemask(eq_shape: VectorShape, mask_shape: VectorShape) -> HirExpr {
        let eq = vec_call(
            eq_shape,
            VectorOp::Eq,
            vec![operand(eq_shape, 0), operand(eq_shape, 1)],
            mask_shape.vec(),
        );
        vec_call(mask_shape, VectorOp::Movemask, vec![eq], HirType::I32)
    }

    fn op_of(expr: &HirExpr) -> Option<VectorOp> {
        match &expr.kind {
            HirExprKind::Call(c) => match c.target {
                HirCallTarget::VectorBuiltin { op, .. } => Some(op),
                _ => None,
            },
            _ => None,
        }
    }

    #[test]
    fn test_fold_integer_eq_movemask_fuses_to_one_node() {
        let i8x16 = VectorShape::new(VectorElem::I8, 16);
        let mut expr = eq_then_movemask(i8x16, i8x16);
        assert!(fold(&mut expr), "an integer-lane pair must fuse");
        assert_eq!(op_of(&expr), Some(VectorOp::EqMovemask));
        let HirExprKind::Call(c) = &expr.kind else {
            panic!("the fused node is a call");
        };
        assert_eq!(c.args.len(), 2, "the fused node takes the Eq's operands");
        assert_eq!(expr.ty, HirType::I32, "the result stays the Movemask's i32");
    }

    /// A float `Eq` reports its mask in the bit-equivalent integer shape,
    /// so the two shapes differ and one node cannot carry both. The pair
    /// must survive untouched — codegen's fused arm rejects float lanes.
    #[test]
    fn test_fold_float_eq_movemask_is_refused() {
        let f32x4 = VectorShape::new(VectorElem::F32, 4);
        let mut expr = eq_then_movemask(f32x4, f32x4.integer_mask());
        assert!(!fold(&mut expr), "a float-lane pair must not fuse");
        assert_eq!(op_of(&expr), Some(VectorOp::Movemask));
    }

    /// A `Movemask` over anything other than an `Eq` — the ordinary
    /// `v.movemask()` — is left alone.
    #[test]
    fn test_fold_bare_movemask_is_untouched() {
        let i8x16 = VectorShape::new(VectorElem::I8, 16);
        let mut expr = vec_call(
            i8x16,
            VectorOp::Movemask,
            vec![operand(i8x16, 0)],
            HirType::I32,
        );
        assert!(!fold(&mut expr), "a bare movemask has no pair to fuse");
        assert_eq!(op_of(&expr), Some(VectorOp::Movemask));
    }
}
