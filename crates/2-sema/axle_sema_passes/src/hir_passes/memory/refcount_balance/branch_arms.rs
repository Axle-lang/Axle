//! A branching `Shared<T>` value whose arms each hand over a count of their own.
//!
//! `let c = flag ? a : b;` (or `a ?? b`, or a `match` / `match type` over live
//! handles) names one of several live handles. The binding owes a
//! scope-exit decrement, as any binding of a strong reference does, but the
//! initialiser is neither a fresh allocation nor a bare alias the balancer can
//! raise: `classify_init` reads it as a fresh count, so no increment is written
//! and the decrement releases a count nobody raised — two releases for one
//! object.
//!
//! The arms are made to agree instead. Each leaf that aliases a live handle gets
//! its own `RefcountInc` (`{ inc(a); a }`), a fresh leaf is left alone, and the
//! whole value is then a fresh count whichever arm runs. Every position that
//! takes ownership of a value — a `let`, an assignment, a `return`, a body's
//! tail — already balances a fresh count, so nothing downstream changes.
//!
//! Asked only at those owning positions. A branching value read once and
//! dropped (`(flag ? a : b).v`, a borrowed argument) raises nothing and is left
//! as it is, since an increment there would have no decrement to meet.
//!
//! An arm whose alias runs an effect (`make().shared`) cannot be raised without
//! running it twice; it keeps its current reading.

use std::mem;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_sema_facts::ownership::rc::{classify_init, is_inc_balanced_shared, RcInitSource};

use super::Walker;

impl Walker<'_> {
    /// Raise the branching value `stmt` hands to an owning position: a `let`'s
    /// initialiser, an assignment's value, a `return` operand.
    pub(super) fn own_branch_arms_taken_by(&mut self, stmt: &mut HirStmt) {
        match &mut stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                if let Some(init) = decl.init.as_mut() {
                    self.own_branch_arms(init);
                }
            }
            HirStmtKind::Expression(expr) => {
                if let HirExprKind::Assign(assign) = &mut expr.kind {
                    self.own_branch_arms(&mut assign.value);
                }
            }
            HirStmtKind::Return(Some(value)) => self.own_branch_arms(value),
            _ => {}
        }
    }

    /// Give every leaf of `value` a count of its own, when `value` is a
    /// branching strong reference a position is about to own.
    ///
    /// The leaves are the ones [`HirExpr::value_leaves`] names — the arms of a
    /// `?:`, a `match`, a `match type`, the two sides of a `??`, through any
    /// nesting and any block tail — so a construct that forwards a sub-value is
    /// classified once, there, and not again here.
    pub(super) fn own_branch_arms(&mut self, value: &mut HirExpr) {
        if !value.is_branching_value() || !is_inc_balanced_shared(&value.ty) {
            return;
        }
        value.for_each_value_leaf_mut(&mut |leaf| self.own_leaf(leaf));
        value.withdraw_branchless_coalesce();
    }

    /// Raise one leaf: an alias by one increment ahead of it.
    fn own_leaf(&mut self, leaf: &mut HirExpr) {
        let RcInitSource::AliasIncDue(source) = classify_init(leaf, self.local_tys) else {
            return;
        };
        let (span, ty) = (leaf.span, leaf.ty.clone());
        let inc = self.mk_inc_stmt(source, span);
        let placeholder = self.build_expr(span, ty.clone(), HirExprKind::NullLiteral);
        let alias = mem::replace(leaf, placeholder);
        let mut raised = HirBlock::new(vec![inc], span);
        raised.result = Some(Box::new(alias));
        *leaf = self.build_expr(span, ty, HirExprKind::Block(Box::new(raised)));
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{
        HirConditional, HirMatch, HirMatchArm, HirMatchType, HirMatchTypeArm, HirMatchTypePattern,
        HirNullCoalesce,
    };
    use axle_hir::pattern::HirPattern;
    use axle_hir::program::{HirFunction, HirLocal, HirProgram};
    use axle_hir::stmt::HirVariableDecl;

    use super::super::run;
    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn shared_ty() -> HirType {
        HirType::HeapShared(Box::new(HirType::I32))
    }

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
    }

    /// A read of the live handle bound to local `id`.
    fn handle(id: u32) -> HirExpr {
        expr(shared_ty(), HirExprKind::Local(LocalId::new(id)))
    }

    /// A condition no arm depends on.
    fn flag() -> HirExpr {
        expr(HirType::Bool, HirExprKind::BoolLiteral(true))
    }

    /// A handle a call hands over: a count of its own, nothing to raise.
    fn fresh_handle() -> HirExpr {
        expr(
            shared_ty(),
            HirExprKind::Call(axle_hir::expr::HirCallExpr {
                target: axle_hir::expr::HirCallTarget::Function(
                    axle_hir_core::ids::FunctionId::new(0),
                ),
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn ternary(then_expr: HirExpr, else_expr: HirExpr) -> HirExpr {
        let ty = then_expr.ty.clone();
        expr(
            ty,
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(flag()),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            }),
        )
    }

    fn coalesce(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        let ty = rhs.ty.clone();
        expr(
            ty,
            HirExprKind::NullCoalesce(HirNullCoalesce {
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                branchless: false,
            }),
        )
    }

    fn matched(bodies: Vec<HirExpr>) -> HirExpr {
        let ty = bodies[0].ty.clone();
        let arms = bodies
            .into_iter()
            .map(|body| HirMatchArm {
                pattern: HirPattern::Wildcard,
                guard: None,
                body,
                span: sp(),
            })
            .collect();
        expr(
            ty,
            HirExprKind::Match(HirMatch {
                scrutinee: Box::new(flag()),
                arms,
            }),
        )
    }

    fn matched_type(bodies: Vec<HirExpr>) -> HirExpr {
        let ty = bodies[0].ty.clone();
        let arms = bodies
            .into_iter()
            .map(|body| HirMatchTypeArm {
                pattern: HirMatchTypePattern::Wildcard,
                body,
                unsupported: None,
            })
            .collect();
        expr(
            ty,
            HirExprKind::MatchType(HirMatchType {
                scrutinee_ty: HirType::I32,
                arms,
            }),
        )
    }

    fn block_ending_in(value: HirExpr) -> HirExpr {
        let ty = value.ty.clone();
        let mut block = HirBlock::new(Vec::new(), sp());
        block.result = Some(Box::new(value));
        expr(ty, HirExprKind::Block(Box::new(block)))
    }

    fn local(id: u32) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            name: format!("l{id}"),
            ty: shared_ty(),
            span: sp(),
            ..Default::default()
        }
    }

    fn decl(local: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local),
                name: format!("l{local}"),
                ty: init.ty.clone(),
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    /// How many leaves of `value` carry a raise of their own: a block whose
    /// statements hold a `RefcountInc`.
    fn raised_leaves(value: &HirExpr) -> usize {
        let own = match &value.kind {
            HirExprKind::Block(block)
                if block.stmts.iter().any(|s| {
                    matches!(&s.kind, HirStmtKind::Expression(e)
                        if matches!(e.kind, HirExprKind::RefcountInc { .. }))
                }) =>
            {
                1
            }
            _ => 0,
        };
        let below = value
            .value_children()
            .map_or(0, |children| children.into_iter().map(raised_leaves).sum());
        own + below
    }

    /// `let c = <branch>;` over the live handles `l0` and `l1`, balanced, and
    /// the initialiser left behind.
    fn balanced_init(branch: HirExpr) -> HirExpr {
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body: HirBlock::new(vec![decl(2, branch)], sp()),
            locals: vec![local(0), local(1), local(2)],
            span: sp(),
            ..Default::default()
        });
        run(&mut prog);
        prog.functions[0]
            .body
            .stmts
            .iter()
            .find_map(|s| match &s.kind {
                HirStmtKind::VariableDecl(d) if d.local == LocalId::new(2) => d.init.clone(),
                _ => None,
            })
            .unwrap_or_else(|| expr(HirType::Unit, HirExprKind::Error))
    }

    #[test]
    fn test_own_branch_arms_raises_both_arms_of_a_ternary() {
        let init = balanced_init(ternary(handle(0), handle(1)));
        assert_eq!(raised_leaves(&init), 2);
    }

    #[test]
    fn test_own_branch_arms_raises_both_sides_of_a_null_coalesce() {
        let init = balanced_init(coalesce(handle(0), handle(1)));
        assert_eq!(raised_leaves(&init), 2);
    }

    #[test]
    fn test_own_branch_arms_raises_every_arm_of_a_match() {
        let init = balanced_init(matched(vec![handle(0), handle(1), handle(0)]));
        assert_eq!(raised_leaves(&init), 3);
    }

    #[test]
    fn test_own_branch_arms_raises_every_arm_of_a_match_type() {
        let init = balanced_init(matched_type(vec![handle(0), handle(1)]));
        assert_eq!(raised_leaves(&init), 2);
    }

    /// Every construct that forwards a sub-value is peeled, in any nesting: a
    /// `??` inside a `match type` arm, a ternary in a block tail.
    #[test]
    fn test_own_branch_arms_reaches_leaves_through_nested_constructs() {
        let nested = matched_type(vec![
            coalesce(handle(0), handle(1)),
            block_ending_in(ternary(handle(1), handle(0))),
        ]);
        assert_eq!(raised_leaves(&balanced_init(nested)), 4);
    }

    /// A leaf that is a fresh count is left alone; only the alias is raised.
    #[test]
    fn test_own_branch_arms_leaves_a_fresh_leaf_alone() {
        let init = balanced_init(coalesce(handle(0), fresh_handle()));
        assert_eq!(raised_leaves(&init), 1);
    }

    /// A count raised on the fallback runs on the fallback's path only: a
    /// `select` over both sides would raise it whichever side is chosen.
    #[test]
    fn test_own_branch_arms_withdraws_the_branchless_stamp_of_a_coalesce() {
        let mut stamped = coalesce(handle(0), handle(1));
        if let HirExprKind::NullCoalesce(nc) = &mut stamped.kind {
            nc.branchless = true;
        }
        let init = balanced_init(stamped);
        let HirExprKind::NullCoalesce(nc) = &init.kind else {
            panic!("the initialiser stays a `??`");
        };
        assert!(!nc.branchless);
    }

    /// A branching value that is not a strong reference owes no count.
    #[test]
    fn test_own_branch_arms_ignores_a_branch_over_plain_values() {
        let ints = ternary(
            expr(HirType::I32, HirExprKind::IntLiteral(1)),
            expr(HirType::I32, HirExprKind::IntLiteral(2)),
        );
        assert_eq!(raised_leaves(&balanced_init(ints)), 0);
    }
}
