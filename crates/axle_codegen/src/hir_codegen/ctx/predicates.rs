//! Small `ProgramCodegen` read-only predicates over a stamped HIR fact —
//! each funnels every call site through one helper so the underlying
//! heuristic / lookup has a single place to patch. Split out of
//! [`super::program_codegen`] to keep that file under the file-length cap
//! (CONV-017); these three are cohesive as "one-line answers to a
//! `TypeId` / `FunctionId` question", not a natural fit for their own
//! taxonomy folder.

use crate::hir_codegen::ctx::ProgramCodegen;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Single answer to *"is this `TypeId` a stdlib handle class?"*.
    /// Funnels every consumer through this helper so the heuristic
    /// has one place to patch when it gains nuance (additional
    /// handle kinds, per-module gating, …).
    pub(in crate::hir_codegen) fn is_stdlib_handle(&self, class_id: axle_hir::TypeId) -> bool {
        self.hir.stdlib_handle_classes.contains(&class_id)
    }

    /// `true` when `class_id`'s `Shared<T>` handle is proven to never cross
    /// a `spawn` (`axle_sema::hir_analyses::thread_locality`). Consulted
    /// only by [`Self::refcount_atomicity`] and the handful of node-less
    /// bare-pointer refcount sites (a closure capture, an env-drop,
    /// `Shared::try_unwrap`) that carry no HIR `RefcountInc`/`RefcountDec`
    /// node to read a stamped `atomicity` off — every other site reads the
    /// node's own field instead of calling this (CONV-001: the fact is
    /// decided once in sema and baked into the node; this is the fallback
    /// for the sites with no node to bake it into).
    fn is_thread_local_shared(&self, class_id: Option<axle_hir::TypeId>) -> bool {
        class_id.is_some_and(|id| self.hir.thread_local_shared_classes.contains(&id))
    }

    /// [`Self::is_thread_local_shared`] projected to the
    /// [`axle_hir::RefcountAtomicity`] shape the refcount emitters take —
    /// the single call the node-less sites above make.
    pub(in crate::hir_codegen) fn refcount_atomicity(
        &self,
        class_id: Option<axle_hir::TypeId>,
    ) -> axle_hir::RefcountAtomicity {
        if self.is_thread_local_shared(class_id) {
            axle_hir::RefcountAtomicity::Plain
        } else {
            axle_hir::RefcountAtomicity::Atomic
        }
    }

    /// Single answer to *"can this callee throw?"*. Wraps
    /// `hir.may_throw_for(fid)` with a pessimistic fallback —
    /// sema marks every native / unresolved fn as may-throw, so a
    /// missing entry conservatively reports `true`.
    pub(in crate::hir_codegen) fn callee_may_throw(&self, fid: axle_hir::FunctionId) -> bool {
        self.hir.may_throw_for(fid)
    }
}
