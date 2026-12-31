//! The release of a value a store displaces while a task launched on it may
//! still run.
//!
//! Releasing at the store would free a buffer a task reads, and releasing
//! nowhere leaks it. When the frame awaits every launch on the local at every
//! normal exit ([`LaunchJoins::AwaitedAtEveryNormalExit`]) the value is bound to
//! a temp at the store and the temp's release is filed for the exits, behind the
//! awaits, the way the release of an object a launch borrowed is.
//!
//! Entry: a store `s = V` of a local the reclaim proof admitted after its tasks
//! (`reclaim_after_tasks`), at the walk position of the store. Exit: the
//! displaced value is held by a snapshot declared ahead of the store and filed
//! under the plan `s` holds, registered in the block that declares `s` for
//! normal exits only; or nothing changed.
//!
//! Only a store that runs on every path to the end of `s`'s own block is
//! served: the snapshot is declared where the store is, so an exit reached
//! around it would release a temp nothing wrote. Any other store keeps leaking
//! its displaced value.
//!
//! [`LaunchJoins::AwaitedAtEveryNormalExit`]: axle_hir_core::verdict::LaunchJoins::AwaitedAtEveryNormalExit

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::HirStmt;

use crate::hir_passes::memory::drop_insertion::ledger::rearm::{RearmedName, StoreReach};
use crate::hir_passes::memory::drop_insertion::ledger::release::Backed;
use crate::hir_passes::memory::drop_insertion::ledger::scope::ExitPaths;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// Whether a store's displaced value was given a release behind the awaits.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum AfterTasks {
    /// The snapshot is declared and its release is registered.
    Filed,
    /// Nothing was done: the store is not provably served, and whatever
    /// releases the displaced value is decided elsewhere.
    Refused,
}

impl Walker<'_> {
    /// File the release of the value the store of `value` into `local`
    /// displaces, behind the awaits of the tasks launched on it.
    pub(super) fn release_displaced_after_tasks(
        &mut self,
        local: LocalId,
        value: &HirExpr,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> AfterTasks {
        let served = self.reclaim_after_tasks.contains(&local)
            && self.callee_returns().local_that_is(value).is_none()
            && self.holds_its_value_alone(local);
        if !served {
            return AfterTasks::Refused;
        }
        let Some(site) = self.rearm_site(local, StoreReach::DeclaringBlock) else {
            return AfterTasks::Refused;
        };
        let Some(plan) = self.releases.plan(&Backed::Local(local)).cloned() else {
            return AfterTasks::Refused;
        };
        let Some(ty) = self.local_tys.get(&local).cloned() else {
            return AfterTasks::Refused;
        };
        let held = self.build_expr(span, ty, HirExprKind::Local(local));
        let snapshot = self.snapshot_into_temp(held, span, out);
        self.minter.lend_to_an_awaited_task(snapshot);
        // A fresh temp backs nothing yet, so the acquired filing is always
        // granted: the snapshot owes the one release the displaced value had.
        let paths = ExitPaths::NormalExitsOnly;
        self.rearm(site, RearmedName::Snapshot { snapshot, paths }, plan);
        AfterTasks::Filed
    }
}
