//! Facts governing how memory is reclaimed: the refcount discipline and the
//! release path a shared block takes.

use axle_hir::{RefcountAtomicity, TypeId};

use crate::hir_codegen::ProgramCodegen;

/// The refcount discipline of an instance of `class_id`, for a site with no
/// HIR refcount node to read a stamped `atomicity` off: a closure capture, an
/// environment drop, `unshare`, an enum's shared payload.
///
/// Read off the set `hir_analyses::thread_locality` proves, through the rule
/// that pass stamps its nodes with ([`RefcountAtomicity::of_class`]). `Atomic`
/// is the safe side: a count wrongly plain races, one wrongly atomic only
/// costs the atomic operation.
pub(in crate::hir_codegen) fn refcount_atomicity(
    cg: &ProgramCodegen<'_, '_>,
    class_id: Option<TypeId>,
) -> RefcountAtomicity {
    RefcountAtomicity::of_class(class_id, &cg.hir.thread_local_shared_classes)
}

/// Whether the program creates no `Weak<T>` (`hir_analyses::shared_weak_usage`),
/// so the weak count is always `1` and the last strong drop releases the block
/// with the bare deallocator. `false` is the safe default, the weak-aware free
/// being correct either way.
pub(in crate::hir_codegen) fn weak_free_is_program_wide(cg: &ProgramCodegen<'_, '_>) -> bool {
    cg.hir.program_weak_free
}
