//! Point each pooled `spawn` of a cloned function at its clone.
//!
//! The launch keeps its node, its runtime and its arguments; only the call it
//! runs names the clone, typed as the clone's `Future<T>`, which a later pass
//! turns into the coroutine the task drives. Every body is walked, the clones'
//! own included: a clone may spawn.
//!
//! Entry: the program with its clones appended. Exit: no pooled `spawn` names
//! a function the plan cloned.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, MethodId, TypeId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind, HirSpawn};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use super::plan::ClonePlan;

/// Retarget every pooled `spawn` of `program` the plan has a clone for.
pub(super) fn spawns(program: &mut HirProgram, plan: &ClonePlan) {
    let methods = program.method_functions().collect();
    let mut walk = Retarget { plan, methods };
    for f in &mut program.functions {
        walk.visit_block(&mut f.body);
    }
}

struct Retarget<'a> {
    plan: &'a ClonePlan,
    /// The function each method slot names.
    methods: HashMap<(TypeId, MethodId), FunctionId>,
}

impl Retarget<'_> {
    /// The clone of the function `target` names, when the plan has one.
    fn clone_named_by(&self, target: &HirCallTarget) -> Option<FunctionId> {
        let natural =
            target.named_function(|class, slot| self.methods.get(&(class, slot)).copied())?;
        self.plan.clone_of(natural)
    }

    /// Run the clone in place of the function `spawn` names.
    fn retarget(&self, spawn: &mut HirSpawn) {
        let Some(call) = spawn.pooled_call_mut() else {
            return;
        };
        let Some(clone) = self.clone_named_by(&call.target) else {
            return;
        };
        call.target = HirCallTarget::Function(clone);
        let result = spawn.call.ty.clone();
        spawn.call.ty = HirType::Future(Box::new(result));
    }
}

impl HirVisitMut for Retarget<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Spawn(spawn) = &mut expr.kind {
            self.retarget(spawn);
        }
        walk_hir_expr_mut(self, expr);
    }
}
