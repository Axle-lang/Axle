//! One clone's body: the natural body copied, its node ids renewed, and each
//! call a machine awaits wrapped in an `await`.
//!
//! The call stays the node it was, its arguments untouched, and becomes the
//! awaited future: a call to a free function now names that function's clone,
//! whose call types as `Future<T>`; a call to a parking native names its twin,
//! which already returns one. The `await` takes the call's place, its id and
//! its type; the call moves under it with a fresh id.
//!
//! Entry: a natural function the plan clones. Exit: its clone, marked `MachineForm::Unlowered`,
//! private, not yet in the function table.

use std::mem;

use axle_diagnostics::{Span, SyntheticReason};
use axle_hir_core::naming::{self, Visibility};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::MachineForm;

use axle_hir::build::id_refresh::refresh_block_ids;
use axle_hir::expr::{HirAwait, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, UnwindEdge};
use axle_hir::program::{HirFunction, HirProgram, NodeIdAllocator};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use axle_sema_facts::call::from_hir::TraitPolicy;
use axle_sema_facts::call::suspending::{SiteWait, SuspendingFrames};

use super::plan::ClonePlan;

/// Cuts the clones of one plan.
pub(super) struct Cutter<'a> {
    pub(super) plan: &'a ClonePlan,
    pub(super) program: &'a HirProgram,
    pub(super) frames: &'a SuspendingFrames,
    pub(super) traits: TraitPolicy<'a>,
}

impl Cutter<'_> {
    /// The clone of `natural`, its body cut.
    ///
    /// The id stays the natural one: `push_function` mints the clone's, which
    /// the plan already counted on.
    pub(super) fn clone_of(&self, natural: &HirFunction, ids: &mut NodeIdAllocator) -> HirFunction {
        let mut clone = natural.clone();
        clone.name = naming::machine_clone_name(&natural.name);
        clone.set_machine(MachineForm::Unlowered);
        clone.c_export = false;
        clone.visibility = Visibility::Private;
        refresh_block_ids(&mut clone.body, ids);
        let mut cut = BodyCut { cutter: self, ids };
        cut.visit_block(&mut clone.body);
        clone
    }

    /// The call a machine awaits in place of a site that waits as `wait`: its
    /// target and the type of the future it returns. `None` for a site that
    /// stays as it is.
    fn awaited(&self, wait: SiteWait) -> Option<(HirCallTarget, HirType)> {
        match wait {
            SiteWait::Machine(callee) => {
                let clone = self.plan.clone_of(callee)?;
                let result = self.program.try_function(callee)?.return_type.clone();
                Some((
                    HirCallTarget::Function(clone),
                    HirType::Future(Box::new(result)),
                ))
            }
            SiteWait::Twin(twin) => {
                let twin = self.program.try_function(twin)?;
                Some((self.program.target_naming(twin), twin.return_type.clone()))
            }
            SiteWait::Nothing | SiteWait::NeedsAStack(_) | SiteWait::Unawaitable(_) => None,
        }
    }
}

/// The walk that wraps one clone's awaited calls.
struct BodyCut<'c, 'a> {
    cutter: &'c Cutter<'a>,
    ids: &'c mut NodeIdAllocator,
}

impl BodyCut<'_, '_> {
    /// Put `await <call to target>` in the place of the call `expr`.
    fn wrap(&mut self, expr: &mut HirExpr, target: HirCallTarget, future: HirType) {
        let HirExprKind::Call(call) = &mut expr.kind else {
            return;
        };
        let call = HirCallExpr {
            target,
            args: mem::take(&mut call.args),
            callee_span: call.callee_span,
            effect: Default::default(),
        };
        let span = Span::inherited_from(expr.span, SyntheticReason::MachineClone);
        let awaited = HirExpr::new(self.ids.fresh(), span, future, HirExprKind::Call(call));
        expr.kind = HirExprKind::Await(HirAwait {
            future: Box::new(awaited),
            unwind: UnwindEdge::default(),
        });
    }
}

impl HirVisitMut for BodyCut<'_, '_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Spawn(spawn) = &mut expr.kind {
            for arg in spawn.launch_args_mut() {
                self.visit_expr(arg);
            }
            return;
        }
        walk_hir_expr_mut(self, expr);
        let cutter = self.cutter;
        let wait = cutter
            .frames
            .expression_wait(cutter.program, cutter.traits, expr);
        if let Some((target, future)) = cutter.awaited(wait) {
            self.wrap(expr, target, future);
        }
    }
}
