//! Facts governing how memory is reclaimed — the refcount discipline and the
//! release path a shared block takes.

use axle_hir::TypeId;

use crate::hir_codegen::ProgramCodegen;

/// Whether `class_id`'s `Shared<T>` handle is proven never to cross a `spawn`
/// (`axle_sema::hir_analyses::thread_locality`).
///
/// Conservative direction: `false`. A handle wrongly seen as thread-local
/// drops to a plain non-atomic refcount and races on the count; one wrongly
/// seen as shared keeps the atomic op and only pays for it.
pub(in crate::hir_codegen) fn is_thread_local_shared(
    cg: &ProgramCodegen<'_, '_>,
    class_id: Option<TypeId>,
) -> bool {
    class_id.is_some_and(|id| cg.hir.thread_local_shared_classes.contains(&id))
}

/// Whether the program creates no `Weak<T>` at all
/// (`axle_sema::hir_analyses::shared_weak_usage`).
///
/// When it does not, the weak count is always `1`, so the last strong drop
/// owns the block and releases it with the bare deallocator instead of the
/// weak-aware free. Conservative direction: `false` — the weak-aware free is
/// correct either way, so an un-run analysis only forgoes the shortcut.
pub(in crate::hir_codegen) fn weak_free_is_program_wide(cg: &ProgramCodegen<'_, '_>) -> bool {
    cg.hir.program_weak_free
}
