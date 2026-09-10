//! Carrier-method spellings of three `read/` facts, kept because the call
//! sites read better as a question asked of `cg` than as a free function.
//! Split out of [`super::program_codegen`] to keep that file under the
//! file-length cap (CONV-017); these three are cohesive as "one-line answers
//! to a `TypeId` / `FunctionId` question", not a natural fit for their own
//! taxonomy folder.
//!
//! Each body is a single delegation into [`crate::hir_codegen::read`], which
//! owns the lookup and the note on which way its default runs. Nothing is
//! cached or re-stored here (CONV-004).

use axle_hir::RefcountAtomicity;

use crate::hir_codegen::ctx::ProgramCodegen;
use crate::hir_codegen::read;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Whether `class_id` names a stdlib handle class — see
    /// [`read::class::is_stdlib_handle`].
    pub(in crate::hir_codegen) fn is_stdlib_handle(&self, class_id: axle_hir::TypeId) -> bool {
        read::class::is_stdlib_handle(self, class_id)
    }

    /// The refcount discipline for a bare-pointer site — the handful of
    /// node-less refcount emissions (a closure capture, an env-drop,
    /// `Shared::try_unwrap`) that carry no HIR `RefcountInc` / `RefcountDec`
    /// node to read a stamped `atomicity` off. Every other site reads the
    /// node's own field instead of calling this (CONV-001: the fact is decided
    /// once in sema and baked into the node; this is the fallback for the sites
    /// with no node to bake it into).
    ///
    /// Reads [`read::memory::is_thread_local_shared`], whose `false` default
    /// keeps the atomic operation.
    pub(in crate::hir_codegen) fn refcount_atomicity(
        &self,
        class_id: Option<axle_hir::TypeId>,
    ) -> axle_hir::RefcountAtomicity {
        if read::memory::is_thread_local_shared(self, class_id) {
            RefcountAtomicity::Plain
        } else {
            RefcountAtomicity::Atomic
        }
    }

    /// Whether a call to `fid` must be followed by the exception poll — see
    /// [`read::function::may_throw`].
    pub(in crate::hir_codegen) fn callee_may_throw(&self, fid: axle_hir::FunctionId) -> bool {
        read::function::may_throw(self, fid)
    }
}
