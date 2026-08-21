//! Arena function-scope emission — the entry-block mark and the
//! matching rewind on every exit edge.
//!
//! The "does this function use the arena?" decision is precomputed by
//! sema's [`axle_sema::hir_analyses::arena_usage`] pass and stored on
//! [`axle_hir::HirFunction::uses_arena`]. Both helpers read that flag
//! off the per-function `EmitState` and are no-ops when it is clear,
//! so an arena-free function pays nothing.
//!
//! ## Why a mark/rewind pair and not a reset
//!
//! The arena is one thread-local chunk pool shared by every frame on
//! the stack. A function that released the whole pool on exit would
//! reclaim the arena objects its *caller* is still holding — a
//! use-after-free across the call boundary. Instead each arena-using
//! frame snapshots the bump position it inherited and rewinds to
//! exactly that, so a callee returns the allocator to the state its
//! caller left it in. Nesting is what makes the tier composable.

use crate::error::CodegenError;
use crate::hir_codegen::alloc::arena_finalizer;
use crate::hir_codegen::alloc::arena_inline::{emit_arena_mark, emit_arena_reset_to_mark};
use crate::hir_codegen::ProgramCodegen;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Snapshot the arena position this frame inherits into the
    /// function's entry block.
    ///
    /// Called from `emit_body` while the builder still sits in the
    /// entry block: the resulting SSA value therefore dominates every
    /// exit edge and needs no stack slot.
    ///
    /// # Errors
    /// Propagates the `axle_arena_mark` emission failure.
    pub(in crate::hir_codegen) fn emit_arena_mark_if_used(&mut self) -> Result<(), CodegenError> {
        if !self.state.bindings.current_fn_uses_arena {
            return Ok(());
        }
        let mark = emit_arena_mark(self)?;
        self.state.bindings.current_fn_arena_mark = Some(mark);
        // The finalizer watermark, captured beside the bump position and gated
        // separately: nearly every arena frame registers nothing, and asking
        // the runtime for a count it will compare against itself is a call
        // those frames must not pay.
        if self.state.bindings.current_fn_uses_arena_finalizers {
            let at = arena_finalizer::emit_mark(self)?;
            self.state.bindings.current_fn_arena_finalizer_mark = Some(at);
        }
        Ok(())
    }

    /// Emit a single `call void @axle_arena_reset_to_mark(...)`
    /// rewinding the arena to the position this frame inherited.
    ///
    /// Called immediately before each `build_return` (explicit return,
    /// implicit tail return, default return) and on every unwind edge.
    /// Must run AFTER any pending defer block — defers may still need
    /// the arena values.
    ///
    /// ## Atomic FFI
    ///
    /// The rewind is atomic at the FFI boundary: codegen passes the
    /// addresses of the three thread-local globals
    /// (`@axle_arena_cursor : i64` / `@axle_arena_chunk_base : ptr` /
    /// `@axle_arena_chunk_end : i64`, matching `ArenaGlobals`) so the
    /// runtime recycles the post-mark chunks AND restores the cursor /
    /// base / end in one call. Folding the two leaves no window where a
    /// caller could observe a stale cursor and produce a use-after-free
    /// on the next allocation.
    ///
    /// # Errors
    /// Propagates the `axle_arena_reset_to_mark` emission failure.
    pub(in crate::hir_codegen) fn emit_arena_rewind_if_used(&mut self) -> Result<(), CodegenError> {
        // Registered teardowns run **before** the rewind: their objects live
        // in the chunks it is about to recycle, so afterwards each destructor
        // would be handed storage already back on the freelist.
        if let Some(at) = self.state.bindings.current_fn_arena_finalizer_mark {
            arena_finalizer::emit_run_to(self, at)?;
        }
        let Some(mark) = self.state.bindings.current_fn_arena_mark else {
            return Ok(());
        };
        emit_arena_reset_to_mark(self, mark)
    }
}
