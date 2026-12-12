//! Substitution for the trivial inliner — the map, and nothing else.
//!
//! The walk, the refusal to descend into a grafted argument and the fresh-id
//! discipline are [`axle_hir::build::splice_expr`], and the map is the shared
//! [`axle_hir::build::PositionalArgs`] — a positional parameter reads its argument,
//! which is what this inliner and the factory inliner both mean — with `self`
//! mapped to the receiver argument for a method. What is left here is the
//! arity contract the gate upstream must honour.

use axle_hir::build::{splice_expr, LeafAction, PositionalArgs, SpliceMap};
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::NodeIdAllocator;

/// Clone `body` with every `Param(idx)` replaced by a clone of `args[idx]` —
/// and, for a method, `self` by the receiver `args[receiver]` — then re-stamp
/// every `HirNodeId` in the result from `ids`, body-original and
/// argument-substituted nodes alike, so the program-wide uniqueness invariant
/// survives inlining.
///
/// `try_inline_call` has already refused an under-supplied call, so every
/// `Param` a body references is covered; a leaf with no matching argument is
/// therefore left as it is rather than reading a neighbour.
pub(super) fn substitute_call(
    body: &HirExpr,
    args: &[HirExpr],
    receiver: Option<usize>,
    ids: &mut NodeIdAllocator,
) -> HirExpr {
    // Sema numbers parameters sequentially from 0, mirroring positional
    // arguments — which is exactly what `PositionalArgs` maps.
    let mut map = CallArgs {
        positional: PositionalArgs::new(args),
        receiver: receiver.and_then(|r| args.get(r)),
    };
    splice_expr(body, &mut map, ids)
}

/// The positional map, plus `self` read as the receiver argument.
struct CallArgs<'a> {
    positional: PositionalArgs<'a>,
    receiver: Option<&'a HirExpr>,
}

impl SpliceMap for CallArgs<'_> {
    fn map_leaf(&mut self, e: &mut HirExpr) -> LeafAction {
        if let (HirExprKind::SelfExpr, Some(receiver)) = (&e.kind, self.receiver) {
            *e = receiver.clone();
            return LeafAction::Substituted;
        }
        self.positional.map_leaf(e)
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId};
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use axle_hir::expr::{HirArithBinary, HirExprKind};
    use axle_hir::program::HirProgram;

    use super::*;

    fn lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn param(idx: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(idx)),
        )
    }

    fn add(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                exactness: Default::default(),
            }),
        )
    }

    #[test]
    fn substitutes_param_with_arg() {
        let body = add(param(0), lit(7));
        let mut program = HirProgram::new();
        program.set_node_id_watermark(100);
        let mut ids = program.take_node_id_allocator();
        let result = substitute_call(&body, &[lit(99)], None, &mut ids);
        program.restore_node_id_allocator(ids);
        let HirExprKind::ArithBinary(ab) = &result.kind else {
            panic!("expected arith");
        };
        assert!(matches!(ab.lhs.kind, HirExprKind::IntLiteral(99)));
        assert!(matches!(ab.rhs.kind, HirExprKind::IntLiteral(7)));
        // Renumbering allocated 3 fresh ids: outer ArithBinary, lhs, rhs.
        assert_eq!(program.node_id_watermark(), 103);
    }
}
