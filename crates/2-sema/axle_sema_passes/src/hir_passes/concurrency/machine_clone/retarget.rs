//! Point each pooled `spawn` of a cloned function at its clone.
//!
//! The launch keeps its node, its runtime and its arguments; only the call it
//! runs names the clone, typed as the clone's `Future<T>`, which a later pass
//! turns into the coroutine the task drives. Every body is walked, the clones'
//! own included: a clone may spawn.
//!
//! Entry: the program with its clones appended. Exit: no pooled `spawn` names
//! a function the plan cloned.

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use super::plan::ClonePlan;

/// Retarget every pooled `spawn` of `program` the plan has a clone for.
pub(super) fn spawns(program: &mut HirProgram, plan: &ClonePlan) {
    let mut walk = Retarget { plan };
    for f in &mut program.functions {
        walk.visit_block(&mut f.body);
    }
}

struct Retarget<'a> {
    plan: &'a ClonePlan,
}

impl HirVisitMut for Retarget<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Spawn(spawn) = &mut expr.kind {
            let clone = spawn.pooled_function().and_then(|f| self.plan.clone_of(f));
            if let (Some(clone), Some(call)) = (clone, spawn.pooled_function_call_mut()) {
                call.target = HirCallTarget::Function(clone);
                let result = spawn.call.ty.clone();
                spawn.call.ty = HirType::Future(Box::new(result));
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}
