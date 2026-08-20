//! Substitution mechanics for the trivial-inliner. Given a callee
//! body and a positional argument list, clone the body with each
//! `Param(idx)` swapped for `args[idx]`, then re-allocate every
//! `HirNodeId` in the substituted subtree so the program-wide
//! "every node id is unique" invariant survives inlining.

use axle_hir::{HirExpr, HirExprKind, NodeIdAllocator, ParamId};

/// Clone `body` while replacing every `Param(idx)` with a clone of
/// `args[idx]`, then re-allocate every `HirNodeId` in the resulting
/// subtree from `next_node_id`. Two passes:
///
/// 1. [`rewrite_params_in_place`] swaps `Param(idx)` nodes for
///    cloned arg subtrees. Arg subtrees keep their original ids
///    here — they get fresh ones in the second pass.
/// 2. [`renumber_in_place`] walks the substituted tree and replaces
///    every node id, drawing from `next_node_id`. Both
///    body-original nodes and arg-substituted nodes get unique ids
///    so the program-wide uniqueness invariant holds.
///
/// The body's HIR shape is small (single arith tree) so the
/// recursive walk has bounded depth.
pub(super) fn substitute_params(
    body: &HirExpr,
    args: &[HirExpr],
    ids: &mut NodeIdAllocator,
) -> HirExpr {
    let mut out = body.clone();
    rewrite_params_in_place(&mut out, args);
    renumber_in_place(&mut out, ids);
    out
}

fn rewrite_params_in_place(expr: &mut HirExpr, args: &[HirExpr]) {
    if let HirExprKind::Param(id) = expr.kind {
        if let Some(arg) = arg_for_param(id, args) {
            *expr = arg.clone();
            return;
        }
    }
    // The trivial-leaf whitelist + its child shape lives on
    // `HirExpr::trivial_leaf_children_mut`. `try_inline_call` rejected
    // expressions outside the whitelist via `is_pure_arith_leaf` and
    // refused under-supplied calls (so every referenced `Param` is
    // covered), so a `None` here only means a leaf with no children —
    // nothing to descend into.
    if let Some(children) = expr.trivial_leaf_children_mut() {
        for child in children {
            rewrite_params_in_place(child, args);
        }
    }
}

/// Replace every `HirNodeId` in `expr` (and recursively, every
/// trivial-leaf descendant) with a fresh id drawn from
/// `next_node_id`. The whitelist + recursion shape is centralised
/// on [`HirExpr::trivial_leaf_children_mut`] — a new variant joining
/// the whitelist updates a single match arm there, not three
/// scattered visitors.
fn renumber_in_place(expr: &mut HirExpr, ids: &mut NodeIdAllocator) {
    expr.id = ids.fresh();
    if let Some(children) = expr.trivial_leaf_children_mut() {
        for child in children {
            renumber_in_place(child, ids);
        }
    }
}

/// Find the call argument matching a callee `Param(id)`. Sema
/// numbers params sequentially starting at 0, mirroring positional
/// args, so the lookup is `args[id.0]`. `try_inline_call` has already
/// refused any call whose `args.len()` is below the callee arity, so a
/// referenced `Param` is always covered; the `Option` exists only to
/// keep this lookup total — a `None` cannot reach a substituted tree
/// that gets hoisted into the caller.
fn arg_for_param(id: ParamId, args: &[HirExpr]) -> Option<&HirExpr> {
    args.get(id.0 as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{ArithOp, HirArithBinary, HirNodeId, HirProgram, HirType};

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
                signedness: axle_hir::ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
            }),
        )
    }

    #[test]
    fn substitutes_param_with_arg() {
        let body = add(param(0), lit(7));
        let mut program = HirProgram::new();
        program.set_node_id_watermark(100);
        let mut ids = program.take_node_id_allocator();
        let result = substitute_params(&body, &[lit(99)], &mut ids);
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
