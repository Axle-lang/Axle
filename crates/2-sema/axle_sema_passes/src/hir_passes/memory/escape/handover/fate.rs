//! What one launch argument owes the task: the release a handed value needs,
//! whether the callee keeps the value itself, and the handover every argument
//! gets before the statement it sits in is examined.
//!
//! Entry: the program's read-only tables, gathered before any body is
//! rewritten. Exit: answers only — nothing here writes the HIR.
//!
//! Which way each default runs: an argument nothing proves is `Lent`, which
//! leaves the launching frame's release where it was. That keeps the frame's
//! behaviour unchanged for every shape this module does not name, and is never
//! a second release: the worker releases only what a stamp tells it to.

use std::collections::HashMap;

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{CountSource, HandedRelease, ReturnedStorage};

use axle_hir::expr::{ArgHandover, HirCallTarget, HirExpr, HirExprKind};

use axle_sema_facts::ownership::provenance::Premises;
use axle_sema_facts::ownership::rc::{classify_init, RcInitSource};
use axle_sema_facts::ownership::retention::OwnershipFacts;

use crate::hir_analyses::memory::launch_result::{
    self, AwaitedValues, ReleaseShapes, ResultProofs,
};

/// The program-level facts a handover is decided from, built once per run.
pub(super) struct FateTables<'a> {
    /// Callee parameter conventions, and what a constructor keeps.
    pub(super) ownership: &'a OwnershipFacts,
    /// What each function leaves its caller holding, by `FunctionId`.
    pub(super) returns_fresh: &'a [ReturnedStorage],
    /// The type tables a release is classified against.
    pub(super) shapes: ReleaseShapes<'a>,
    /// Whether a launch's value is its consumer's — see
    /// [`ResultProofs::result_may_borrow_arguments`].
    pub(super) results: ResultProofs<'a>,
}

impl Premises for FateTables<'_> {
    fn call_hands_over(&self, target: &HirCallTarget) -> bool {
        self.target_verdict(target)
            .is_some_and(ReturnedStorage::caller_solely_owns)
    }
}

impl FateTables<'_> {
    /// The release the launching frame would run for a value of type `ty`, now
    /// owed by the worker; `None` for a shape with no release of its own. The
    /// classification is shared with a `Thread` entry's result
    /// (`release_of` in `launch_result`).
    pub(super) fn release_of(&self, ty: &HirType) -> Option<HandedRelease> {
        launch_result::release_of(ty, self.shapes)
    }

    fn target_verdict(&self, target: &HirCallTarget) -> Option<ReturnedStorage> {
        let function = self.ownership.resolve(target)?;
        self.returns_fresh.get(function.index()).copied()
    }

    /// `true` when the launched target keeps argument `index` past its return:
    /// an `own` parameter, a parameter it parks somewhere, a constructor
    /// argument stored in a field — or a target this cannot resolve. The
    /// callee then releases it, and the worker must not.
    pub(super) fn callee_keeps(&self, launched: &HirExpr, index: usize) -> bool {
        match &launched.kind {
            HirExprKind::Call(call) => self.ownership.retains_arg(&call.target, index),
            _ => launched
                .allocation_ctor_fid()
                .is_none_or(|fid| self.ownership.ctor_keep_of_fid(fid, index).retains()),
        }
    }

    /// The handover `arg` gets whatever statement it sits in.
    ///
    /// A strong reference is co-owned: a name the frame keeps is raised for
    /// the task, a fresh reference is handed over. A handle held by a local is
    /// abandoned to the task; one read out of a field or an element stays its
    /// holder's to close.
    ///
    /// A fresh value nobody names — `spawn f(new Obj())` — is transferred,
    /// since no frame release exists for it to replace. A named owned value is
    /// decided by the statement walk ([`super::last_use`]), not here.
    pub(super) fn baseline(
        &self,
        launched: &HirExpr,
        index: usize,
        arg: &HirExpr,
        local_tys: &HashMap<LocalId, HirType>,
    ) -> ArgHandover {
        if arg.ty.is_strong_refcounted() {
            // A name is always raised: its binding keeps its own dec, so a
            // reading that took it for a fresh count would drop it twice.
            let count = match classify_init(arg, local_tys) {
                RcInitSource::SoleOwner if !arg.peel_casts().is_pure_leaf() => CountSource::Handed,
                RcInitSource::SoleOwner
                | RcInitSource::AliasIncDue(_)
                | RcInitSource::AliasIncImpossible => CountSource::Raised,
            };
            return ArgHandover::CoOwned {
                class: arg.ty.peel_class_id(),
                count,
            };
        }
        if self.callee_keeps(launched, index) {
            return ArgHandover::Lent;
        }
        if self.is_handle(&arg.ty) {
            return match arg.kind {
                HirExprKind::Local(_) => ArgHandover::Abandoned,
                _ => ArgHandover::Lent,
            };
        }
        if self.is_fresh_value(arg) && !self.results.result_may_borrow_arguments(launched) {
            if let Some(release) = self.release_of(&arg.ty) {
                return ArgHandover::Transferred(release);
            }
        }
        ArgHandover::Lent
    }

    /// `true` when `value` is storage obtained at this expression: an
    /// allocation, or a call proven to hand its caller sole ownership.
    pub(super) fn is_fresh_value(&self, value: &HirExpr) -> bool {
        self.provenance_of(value).owes_a_release()
    }

    /// `true` when a binding initialised with `init` holds storage this frame
    /// obtained — the fresh values above, and an awaited result whose launch
    /// is proven to hand it over ([`AwaitedValues::awaited_owned`]). A result
    /// awaited from a launch nothing proves may be an alias its real owner
    /// releases, so handing it to a task would release it twice.
    pub(super) fn frame_obtained(&self, init: &HirExpr, awaited: &AwaitedValues<'_>) -> bool {
        self.is_fresh_value(init) || awaited.awaited_owned(init)
    }

    /// `true` for a stdlib handle class, however the type spells its owner.
    ///
    /// Asked of the type, not of the argument's shape, because a handle is an
    /// `i64` index whatever expression produced it.
    pub(super) fn is_handle(&self, ty: &HirType) -> bool {
        ty.sole_owned_class_id()
            .is_some_and(|id| self.shapes.handles.contains(&id))
    }
}
