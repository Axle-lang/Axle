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

use std::collections::{HashMap, HashSet};

use axle_hir::{
    ArgHandover, CountSource, FunctionId, HandedRelease, HirExpr, HirExprKind, HirType, LocalId,
    TypeId,
};

use axle_hir_facts::ownership::rc::{classify_init, RcInitSource};
use axle_hir_facts::ownership::reclaim::is_fresh_owned_alloc;
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::place::alias::peel_transparent;

use super::last_use::peel_casts;
use crate::hir_analyses::memory::launch_result::{
    self, result_may_borrow_arguments, AwaitedValues, ReleaseShapes, ResultProofs,
};
use crate::hir_passes::memory::drop_insertion::returns_fresh::ReturnedStorage;

/// The program-level facts a handover is decided from, built once per run.
pub(super) struct FateTables<'a> {
    /// Callee parameter conventions, and what a constructor keeps.
    pub(super) ownership: &'a OwnershipFacts,
    /// What each function leaves its caller holding, by `FunctionId.0`.
    pub(super) returns_fresh: &'a [ReturnedStorage],
    /// The classes and structs with a registered destructor.
    pub(super) destructors: &'a HashSet<TypeId>,
    /// Every `TypeId` that names a class.
    pub(super) classes: &'a HashSet<TypeId>,
    /// Every `TypeId` that names a struct.
    pub(super) structs: &'a HashSet<TypeId>,
    /// The stdlib handle classes — a registry index, not storage.
    pub(super) handles: &'a HashSet<TypeId>,
    /// Per handle class, its native `__release` teardown
    /// ([`axle_hir::HirProgram::stdlib_handle_teardowns`]).
    pub(super) handle_teardowns: &'a HashMap<TypeId, FunctionId>,
    /// Whether a launch's value is its consumer's — see
    /// [`Self::result_may_borrow_arguments`].
    pub(super) results: ResultProofs<'a>,
}

impl FateTables<'_> {
    /// The release the launching frame would run for a value of type `ty`, now
    /// owed by the worker; `None` for a shape with no release of its own. The
    /// classification is shared with a `Thread` entry's result
    /// (`release_of` in `launch_result`).
    pub(super) fn release_of(&self, ty: &HirType) -> Option<HandedRelease> {
        launch_result::release_of(
            ty,
            ReleaseShapes {
                destructors: self.destructors,
                classes: self.classes,
                structs: self.structs,
                handles: self.handles,
            },
        )
    }

    /// The walk a `Thread` entry's discarded result is owed: its `T[]` buffer,
    /// its struct's destructor, or its stdlib handle's `__release` — none of
    /// which an `AsyncDropKind` names. Kept only when the entry is proven to
    /// hand its caller ownership of the value — the proof every release of a
    /// launch's value reads — so an entry that may return storage its caller
    /// still holds leaks it rather than releasing it twice.
    ///
    /// Asked here, beside the argument handovers, because the sole-owner verdict
    /// for an array, a struct or a handle return is computed by this pass's own
    /// tables: the `returns_fresh_alloc` stamp the analyses phase reads covers
    /// an owned object only.
    ///
    /// A handle is not a `release_of` shape — its value is an `i64` index, and
    /// `release_of` refuses the class so a handle **argument** stays
    /// [`ArgHandover::Abandoned`] rather than transferring a slot the frame may
    /// still name. A `Thread` entry's result is different: the worker built it
    /// and is its last holder, so the class's `__release` is the release it is
    /// owed. Read off [`Self::handle_teardowns`]; a class without one (no
    /// declared `HANDLE_RELEASE_METHOD`) is left un-released, a leak rather than
    /// a second `handles::release` of a live index.
    pub(super) fn thread_result_walk(&self, launched: &HirExpr) -> Option<HandedRelease> {
        if !self.results.launched_hands_over(launched) {
            return None;
        }
        if let Some(class) = launched.ty.sole_owned_class_id() {
            if let Some(&teardown) = self.handle_teardowns.get(&class) {
                return Some(HandedRelease::Handle(teardown));
            }
        }
        self.release_of(&launched.ty)
            .filter(|release| matches!(release, HandedRelease::Array(_) | HandedRelease::Struct(_)))
    }

    /// `true` when the launched target keeps argument `index` past its return:
    /// an `own` parameter, a parameter it parks somewhere, a constructor
    /// argument stored in a field — or a target this cannot resolve. The
    /// callee then releases it, and the worker must not.
    pub(super) fn callee_keeps(&self, launched: &HirExpr, index: usize) -> bool {
        match &launched.kind {
            HirExprKind::Call(call) => self.ownership.retains_arg(&call.target, index),
            _ => match launched.allocation_ctor_type() {
                Some(class) => self.ownership.ctor_retains_arg(class.0, index),
                None => true,
            },
        }
    }

    /// The handover `arg` gets whatever statement it sits in.
    ///
    /// A strong reference is co-owned: a name the frame keeps is raised for
    /// the task, a fresh reference is handed over. A handle is abandoned. A
    /// fresh value nobody names — `spawn f(new Obj())` — is transferred, since
    /// no frame release exists for it to replace. A named owned value is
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
                RcInitSource::SoleOwner if !names_a_binding(arg) => CountSource::Handed,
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
        if self.is_fresh_value(arg) && !self.result_may_borrow_arguments(launched) {
            if let Some(release) = self.release_of(&arg.ty) {
                return ArgHandover::Transferred(release);
            }
        }
        ArgHandover::Lent
    }

    /// `true` when the value `launched` returns may name storage one of its
    /// arguments owns — `fn child(h : Holder) : Node { return h.n; }`. No
    /// argument of such a launch is handed to the task: the worker would
    /// release it, and the field with it, under the value the task resolved
    /// to. Kept with the frame, an argument is released at the frame's scope
    /// exit, after the frame's own `await` of it.
    ///
    /// A scalar or a `Shared<T>` result names nothing an argument owns (a
    /// `Shared` carries a count of its own), and a value the target is proven
    /// to hand over was made for the caller.
    pub(super) fn result_may_borrow_arguments(&self, launched: &HirExpr) -> bool {
        result_may_borrow_arguments(&launched.ty, self.results.launched_hands_over(launched))
    }

    /// `true` when `value` is storage obtained at this expression: an
    /// allocation, or a call proven to hand its caller sole ownership.
    pub(super) fn is_fresh_value(&self, value: &HirExpr) -> bool {
        let leaf = peel_transparent(value);
        if is_fresh_owned_alloc(leaf) {
            return true;
        }
        let HirExprKind::Call(call) = &leaf.kind else {
            return false;
        };
        self.ownership.resolve(&call.target).is_some_and(|fid| {
            self.returns_fresh
                .get(fid as usize)
                .is_some_and(|s| s.caller_solely_owns())
        })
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
    fn is_handle(&self, ty: &HirType) -> bool {
        ty.sole_owned_class_id()
            .is_some_and(|id| self.handles.contains(&id))
    }
}

/// `true` when `arg` reads a binding — a local, a parameter or the receiver —
/// through nothing but casts.
fn names_a_binding(arg: &HirExpr) -> bool {
    matches!(
        peel_casts(arg).kind,
        HirExprKind::Local(_) | HirExprKind::Param(_) | HirExprKind::SelfExpr
    )
}
