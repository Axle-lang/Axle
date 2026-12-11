//! Arena function-scope emission — the entry-block mark and the matching
//! rewind on every exit edge. Both are no-ops for a function sema's
//! `arena_usage` left unflagged, so an arena-free function pays nothing.
//!
//! A mark/rewind pair rather than a reset because the arena is one chunk pool
//! shared by every frame on the context's stack: releasing the whole pool on
//! exit would reclaim objects the *caller* still holds. Each arena-using frame
//! rewinds to the position it inherited, which is what makes nesting compose.

use axle_codegen_llvm_kernel::ir::Int;

use crate::error::CodegenError;
use crate::hir_codegen::alloc::arena_finalizer;
use crate::hir_codegen::alloc::arena_inline::{emit_arena_mark, emit_arena_reset_to_mark};
use crate::hir_codegen::{read, ProgramCodegen};

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Snapshots the arena position this frame inherits.
    ///
    /// Called from `emit_body` while the builder sits in the entry block, so the
    /// SSA value dominates every exit edge and needs no slot.
    pub(in crate::hir_codegen) fn emit_arena_mark_if_used(&mut self) -> Result<(), CodegenError> {
        if !self.current_fn().is_some_and(read::function::uses_arena) {
            return Ok(());
        }
        let mark = emit_arena_mark(self)?;
        self.state.bindings.current_fn_arena_mark = Some(mark);
        // Gated apart from the bump mark: most arena frames register no teardown
        // and must not pay the runtime call.
        if self
            .current_fn()
            .is_some_and(read::function::uses_arena_finalizers)
        {
            let at = arena_finalizer::emit_mark(self)?;
            self.state.bindings.current_fn_arena_finalizer_mark = Some(at);
        }
        Ok(())
    }

    /// Leaves one arena scope: runs the teardowns registered inside it, then
    /// rewinds the bump position to the mark they were captured beside.
    ///
    /// The order is the invariant: a teardown's object lives in a chunk the
    /// rewind is about to recycle, so running it afterwards hands a destructor
    /// storage already on the freelist. The function frame and every
    /// per-iteration loop scope leave through here.
    pub(in crate::hir_codegen) fn emit_arena_scope_exit(
        &mut self,
        finalizer_mark: Option<Int<'ctx>>,
        mark: Option<Int<'ctx>>,
    ) -> Result<(), CodegenError> {
        if let Some(at) = finalizer_mark {
            arena_finalizer::emit_run_to(self, at)?;
        }
        let Some(mark) = mark else {
            return Ok(());
        };
        emit_arena_reset_to_mark(self, mark)
    }

    /// Rewinds the arena to the position this frame inherited, just before each
    /// function exit and on every unwind edge. Runs after any pending defer
    /// block, which may still need the arena values.
    ///
    /// One call recycles the post-mark chunks and restores the cursor, base and
    /// end globals (`ArenaGlobals`) together, so no caller sees a stale cursor.
    pub(in crate::hir_codegen) fn emit_arena_rewind_if_used(&mut self) -> Result<(), CodegenError> {
        let finalizer_mark = self.state.bindings.current_fn_arena_finalizer_mark;
        let mark = self.state.bindings.current_fn_arena_mark;
        self.emit_arena_scope_exit(finalizer_mark, mark)
    }
}
