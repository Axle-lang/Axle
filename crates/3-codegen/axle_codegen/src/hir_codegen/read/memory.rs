//! Facts governing how memory is reclaimed: the refcount discipline and the
//! release path a shared block takes.

use axle_hir::TypeId;

use crate::hir_codegen::ProgramCodegen;

/// Whether `class_id`'s `Shared<T>` handle is proven never to cross a `spawn`
/// (`hir_analyses::thread_locality`). `false` is the safe default: a handle
/// wrongly thread-local drops to a non-atomic count and races, while one wrongly
/// shared only pays for the atomic op.
pub(in crate::hir_codegen) fn is_thread_local_shared(
    cg: &ProgramCodegen<'_, '_>,
    class_id: Option<TypeId>,
) -> bool {
    class_id.is_some_and(|id| cg.hir.thread_local_shared_classes.contains(&id))
}

/// Whether the program creates no `Weak<T>` (`hir_analyses::shared_weak_usage`),
/// so the weak count is always `1` and the last strong drop releases the block
/// with the bare deallocator. `false` is the safe default, the weak-aware free
/// being correct either way.
pub(in crate::hir_codegen) fn weak_free_is_program_wide(cg: &ProgramCodegen<'_, '_>) -> bool {
    cg.hir.program_weak_free
}
