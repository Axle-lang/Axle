//! Cleanup-stack and defer-stack flushing on function-exit terminators.
//!
//! `synchronized` mutex unlocks live on `state.scopes.cleanup_stack`;
//! `defer { stmt }` payloads on `state.scopes.defer_stack`. Both stacks
//! must drain before any function-exit terminator (`return` /
//! `throw`) so resources are released in source order.

use super::cleanup;
use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::hir_codegen::runtime_call::RuntimeReturn;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Emit every pending [`Cleanup`] before a function-exit
    /// terminator (`lower_return` / `lower_throw`). Walks the stack
    /// top-to-bottom; frames stay in place so the owning
    /// `lower_synchronized` can still pop on normal block exit (the
    /// `current_block_is_terminated` guard there avoids double-emission).
    pub(in crate::hir_codegen) fn emit_pending_cleanups(&mut self) -> Result<(), CodegenError> {
        self.emit_cleanups_above_depth(0)
    }

    /// Total number of [`Cleanup`] entries currently pending across
    /// every frame on `cleanup_stack`. Snapshot at try-scope push
    /// time so unwind paths can emit only the cleanups registered
    /// *inside* the try body (`emit_cleanups_above_depth`).
    pub(in crate::hir_codegen) fn current_cleanup_depth(&self) -> usize {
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
    pub(in crate::hir_codegen) fn emit_cleanups_above_depth(
        &mut self,
        target_depth: usize,
    ) -> Result<(), CodegenError> {
        let mut to_emit = self.current_cleanup_depth().saturating_sub(target_depth);
        if to_emit == 0 {
            return Ok(());
        }
        // `Cleanup` is `Copy`; re-read each element from `cg.state` by
        // index so we don't clone the whole `cleanup_stack` just to
        // dodge the borrow held across `emit_cleanup(self, …)` (which
        // needs `&mut self`).
        let frame_count = self.state.scopes.cleanup_stack.len();
        for fi in (0..frame_count).rev() {
            let frame_len = self.state.scopes.cleanup_stack[fi].len();
            for ci in (0..frame_len).rev() {
                if to_emit == 0 {
                    return Ok(());
                }
                let cleanup = self.state.scopes.cleanup_stack[fi][ci];
                cleanup::emit_cleanup(self, cleanup)?;
                to_emit -= 1;
            }
        }
        Ok(())
    }

    /// Emit one `axle_string_free` per owned-`AxleString` local
    /// registered by `lower_variable_decl`. Each entry is loaded
    /// fresh from its alloca and handed to the runtime free; the
    /// runtime tolerates a null pointer so no init-check is needed.
    /// Does not drain — the vec is read on every exit path; it's
    /// emptied by [`crate::hir_codegen::EmitFnCtx`]'s reset between fns.
    pub(in crate::hir_codegen) fn emit_owned_ffi_string_frees(
        &mut self,
    ) -> Result<(), CodegenError> {
        use super::llvm_helpers::BasicValueExt;
        if self.state.scopes.owned_ffi_strings.is_empty() {
            return Ok(());
        }
        let opaque_ptr_ty = self.opaque_ptr_type();
        let len = self.state.scopes.owned_ffi_strings.len();
        for i in (0..len).rev() {
            let alloca = self.state.scopes.owned_ffi_strings[i];
            let buf = self.mcg.builder.build_load(
                opaque_ptr_ty,
                alloca,
                crate::labels::LL_FFI_STR_PTR,
            )?;
            let buf_ptr = buf.expect_pointer("ffi_string_free")?;
            RuntimeCall::new(
                self,
                axle_common::abi::symbol::STRING_FREE,
                RuntimeReturn::Void,
            )
            .arg_ptr(buf_ptr)
            .build(crate::labels::LL_FFI_STR_FREE_CALL)?;
        }
        Ok(())
    }

    /// Emit any deferred statements registered in the current function
    /// frame in LIFO order, without popping the frame itself (`return`
    /// may be the first of several terminators in a body). Returns
    /// early on the first error so partial emission stays consistent.
    pub(in crate::hir_codegen) fn flush_pending_defers(&mut self) -> Result<(), CodegenError> {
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
            if let Err(e) = crate::hir_codegen::dispatch_stmt::lower(self, &stmt) {
                // Restore the popped statement on the failure path so
                // the defer stack stays coherent — a later retry can
                // resume from the same point instead of silently
                // dropping the deferred body.
                if let Some(frame) = self.state.scopes.defer_stack.last_mut() {
                    frame.push(stmt);
                }
                return Err(e);
            }
        }
    }

    /// Total number of deferred statements pending across every
    /// frame of `defer_stack`. Snapshotted at loop entry so
    /// `lower_break` / `lower_continue` only fire the defers
    /// registered inside the loop body.
    pub(in crate::hir_codegen) fn current_defer_depth(&self) -> usize {
        self.state.scopes.defer_stack.iter().map(|f| f.len()).sum()
    }

    /// Pop and emit every deferred statement registered strictly
    /// above `floor`. Restores popped statements on error so the
    /// stack stays coherent.
    pub(in crate::hir_codegen) fn flush_pending_defers_above_depth(
        &mut self,
        floor: usize,
    ) -> Result<(), CodegenError> {
        loop {
            if self.current_defer_depth() <= floor {
                return Ok(());
            }
            let Some(stmt) = self
                .state
                .scopes
                .defer_stack
                .last_mut()
                .and_then(|frame| frame.pop())
            else {
                return Ok(());
            };
            if let Err(e) = crate::hir_codegen::dispatch_stmt::lower(self, &stmt) {
                if let Some(frame) = self.state.scopes.defer_stack.last_mut() {
                    frame.push(stmt);
                }
                return Err(e);
            }
        }
    }

    /// Emit `axle_string_free` for every owned `AxleString`
    /// registered strictly above `floor`. Mirrors the function-exit
    /// path's [`Self::emit_owned_ffi_string_frees`] but bounded to
    /// the entries pushed inside the enclosing loop body.
    pub(in crate::hir_codegen) fn emit_owned_ffi_string_frees_above_depth(
        &mut self,
        floor: usize,
    ) -> Result<(), CodegenError> {
        use super::llvm_helpers::BasicValueExt;
        let len = self.state.scopes.owned_ffi_strings.len();
        if len <= floor {
            return Ok(());
        }
        let opaque_ptr_ty = self.opaque_ptr_type();
        for i in (floor..len).rev() {
            let alloca = self.state.scopes.owned_ffi_strings[i];
            let buf = self.mcg.builder.build_load(
                opaque_ptr_ty,
                alloca,
                crate::labels::LL_FFI_STR_PTR,
            )?;
            let buf_ptr = buf.expect_pointer("ffi_string_free")?;
            RuntimeCall::new(
                self,
                axle_common::abi::symbol::STRING_FREE,
                RuntimeReturn::Void,
            )
            .arg_ptr(buf_ptr)
            .build(crate::labels::LL_FFI_STR_FREE_CALL)?;
            // Null the slot after freeing: this entry stays registered in
            // `owned_ffi_strings`, so the function-exit sweep (and any outer
            // loop's break/continue) would otherwise free the same buffer
            // again. The runtime tolerates null, so a re-free now no-ops; a
            // loop re-entry re-initialises the slot via the decl's zero-init.
            self.mcg
                .builder
                .build_store(alloca, opaque_ptr_ty.const_null())?;
        }
        Ok(())
    }

    /// Number of `finally` frames currently active. Snapshotted at
    /// loop / try-scope entry so abrupt-exit paths fire only the
    /// `finally` bodies of the constructs actually being left.
    pub(in crate::hir_codegen) fn current_finally_depth(&self) -> usize {
        self.state.scopes.finally_stack.len()
    }

    /// Emit the `finally` body of every try-construct whose frame sits
    /// strictly above `floor`, innermost-first, before an abrupt
    /// control transfer (`return` / `break` / `continue` / `throw` out
    /// of a catch body) leaves those constructs. The normal-completion
    /// and rethrow paths run `finally` through the `TryCatchLayout`
    /// blocks instead — this helper covers only the paths that bypass
    /// those blocks.
    ///
    /// The frames are detached for the duration of the emission (and
    /// re-attached after) so a `return` / `throw` *inside* a `finally`
    /// body cannot re-enter the same frame — it sees only the
    /// constructs below `floor`. This prevents unbounded recursion on
    /// `try { return } finally { return }` and gives the documented
    /// "a `finally` that exits abruptly supersedes the in-flight
    /// transfer" semantics: once a finally body terminates the block,
    /// the remaining (outer) finallies and the caller's own terminator
    /// are skipped via the `current_block_is_terminated` guard.
    pub(in crate::hir_codegen) fn emit_finallies_above_depth(
        &mut self,
        floor: usize,
    ) -> Result<(), CodegenError> {
        if self.state.scopes.finally_stack.len() <= floor {
            return Ok(());
        }
        let detached = self.state.scopes.finally_stack.split_off(floor);
        let mut result = Ok(());
        for body in detached.iter().rev() {
            if self.current_block_is_terminated() {
                break;
            }
            if let Err(e) = crate::hir_codegen::dispatch_stmt::lower_block(self, body) {
                result = Err(e);
                break;
            }
        }
        self.state.scopes.finally_stack.extend(detached);
        result
    }
}
