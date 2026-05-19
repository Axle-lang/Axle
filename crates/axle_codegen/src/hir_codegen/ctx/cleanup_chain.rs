//! Cleanup-stack and defer-stack flushing on function-exit terminators.
//!
//! `synchronized` mutex unlocks live on `state.scopes.cleanup_stack`;
//! `defer { stmt }` payloads on `state.scopes.defer_stack`. Both stacks
//! must drain before any function-exit terminator (`return` /
//! `throw`) so resources are released in source order.

use super::ProgramCodegen;
use crate::error::CodegenError;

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
                super::cleanup::emit_cleanup(self, cleanup)?;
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
    /// emptied by [`super::super::EmitFnCtx`]'s reset between fns.
    pub(in crate::hir_codegen) fn emit_owned_ffi_string_frees(
        &mut self,
    ) -> Result<(), CodegenError> {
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
            let buf_ptr = match buf {
                inkwell::values::BasicValueEnum::PointerValue(p) => p,
                _ => {
                    return Err(crate::error::internal_err(
                        crate::error::msg::FFI_STRING_FREE_NON_PTR,
                    ));
                }
            };
            crate::hir_codegen::runtime_call::RuntimeCall::new(
                self,
                axle_common::abi::symbol::STRING_FREE,
                crate::hir_codegen::runtime_call::RuntimeReturn::Void,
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
