//! Cleanup-stack and defer-stack flushing on function-exit terminators.
//!
//! `synchronized` mutex unlocks live on `state.scopes.cleanup_stack`;
//! `defer { stmt }` payloads on `state.scopes.defer_stack`. Both stacks
//! must drain before any function-exit terminator (`return` /
//! `throw`) so resources are released in source order.

use super::emit_state::Cleanup;
use super::ProgramCodegen;
use crate::error::CodegenError;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Emit every pending [`Cleanup`] before a function-exit
    /// terminator (`lower_return` / `throw_stmt`). Walks the stack
    /// top-to-bottom; frames stay in place so the owning
    /// `synchronized_stmt` can still pop on normal block exit (the
    /// `current_block_is_terminated` guard there avoids double-emission).
    pub(crate) fn emit_pending_cleanups(&mut self) -> Result<(), CodegenError> {
        self.emit_cleanups_above_depth(0)
    }

    /// Total number of [`Cleanup`] entries currently pending across
    /// every frame on `cleanup_stack`. Snapshot at try-scope push
    /// time so unwind paths can emit only the cleanups registered
    /// *inside* the try body (`emit_cleanups_above_depth`).
    pub(crate) fn current_cleanup_depth(&self) -> usize {
        self.state
            .scopes
            .cleanup_stack
            .iter()
            .map(|f| f.len())
            .sum()
    }

    /// Emit pending cleanups whose stack position is **strictly
    /// above** `target_depth` — i.e. the ones registered after the
    /// matching scope was pushed. Used on unwind paths that route
    /// to a try-scope still englobed by an outer `synchronized`
    /// (etc.): the englobing scope's cleanup will fire on its own
    /// normal-fall-through or on a later, function-leaving unwind,
    /// so emitting it here would cause a double-unlock.
    pub(crate) fn emit_cleanups_above_depth(
        &mut self,
        target_depth: usize,
    ) -> Result<(), CodegenError> {
        let to_emit = self.current_cleanup_depth().saturating_sub(target_depth);
        if to_emit == 0 {
            return Ok(());
        }
        // Collect the `to_emit` cleanups by value (Cleanup is Copy) so the
        // `emit_cleanup` call below — which takes `&mut self` — doesn't
        // overlap with the borrow on `self.state.scopes.cleanup_stack`.
        // Replaces a former `Vec<Vec<Cleanup>>::clone()` of the whole
        // stack: same allocation count, smaller payload (one flat Vec of
        // `Copy` enum values vs nested Vec clones).
        let mut pending: Vec<Cleanup<'ctx>> = Vec::with_capacity(to_emit);
        for frame in self.state.scopes.cleanup_stack.iter().rev() {
            for cleanup in frame.iter().rev() {
                if pending.len() == to_emit {
                    break;
                }
                pending.push(*cleanup);
            }
            if pending.len() == to_emit {
                break;
            }
        }
        for cleanup in pending {
            super::cleanup::emit_cleanup(self, cleanup)?;
        }
        Ok(())
    }

    /// Emit any deferred statements registered in the current function
    /// frame in LIFO order, without popping the frame itself (`return`
    /// may be the first of several terminators in a body). Returns
    /// early on the first error so partial emission stays consistent.
    pub(crate) fn flush_pending_defers(&mut self) -> Result<(), CodegenError> {
        // ★ KEY FIX: if `stmt::lower` returns Err, the popped stmt would be lost.
        // We restore it on the failure path so the defer stack stays
        // coherent — a later retry can resume from the same point
        // instead of silently dropping the deferred statement.
        loop {
            let Some(stmt) = self
                .state
                .scopes
                .defer_stack
                .last_mut()
                .and_then(|frame| frame.pop())
            else {
                return Ok(());
            };
            if let Err(e) = super::super::dispatch_stmt::lower(self, &stmt) {
                if let Some(frame) = self.state.scopes.defer_stack.last_mut() {
                    frame.push(stmt);
                }
                return Err(e);
            }
        }
    }
}
