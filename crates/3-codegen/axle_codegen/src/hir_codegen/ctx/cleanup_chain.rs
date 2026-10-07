//! Cleanup-stack flushing on function-exit terminators.
//!
//! `synchronized` mutex unlocks live on `state.scopes.cleanup_stack`,
//! owned FFI string buffers on `state.scopes.owned_ffi_strings`. Both
//! must drain before any function-exit terminator (`return` / `throw`)
//! so resources are released in source order.
//!
//! Caught-exception objects ([`CaughtExceptionOwner`](super::CaughtExceptionOwner))
//! are the exception to that "on every terminator": a rethrow re-stashes the
//! pointer instead of releasing it, and a rethrow is the one throw edge with an
//! owner on the stack — sema's `binding_owned` is `false`, so none is pushed.
//! Every other throw edge sweeps them against a floor: `0` when the exception
//! leaves the frame (through `cleanup::steps::emit`), or the target `try`'s
//! `caught_exception_depth` when it routes to an enclosing scope.

use axle_common::abi::symbol;

use axle_codegen_kernel::ir::{Addr, Block, Int};

use super::{cleanup, ProgramCodegen};
use crate::error::CodegenError;
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::hir_codegen::{dispatch_stmt, LoopContext};
use crate::labels;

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

    /// Free a single owned-`AxleString` slot: load the libc buffer from
    /// `alloca`, hand it to the runtime free, then null the slot. The
    /// null-store is the load-bearing half — once a slot is freed it must
    /// never be freed again, and a single `owned_ffi_strings` entry is
    /// visible to several exit paths (the function-exit sweep, an
    /// enclosing loop's break/continue sweep). Nulling after every free
    /// makes a second sweep of the same slot a no-op (the runtime free
    /// reads null) regardless of how many paths reach it, so the
    /// double-free guarantee holds without relying on the runtime free
    /// being idempotent. A loop re-entry re-initialises the slot via the
    /// decl's zero-init before the next assignment.
    fn free_owned_ffi_slot(&mut self, alloca: Addr<'ctx>) -> Result<(), CodegenError> {
        let opaque_ptr_ty = self.pointer_type();
        let buf_ptr = self.ir().load_ptr_at(alloca, labels::LL_FFI_STR_PTR)?;
        RuntimeCall::new(self, symbol::STRING_FREE)
            .arg(buf_ptr)
            .build(labels::LL_FFI_STR_FREE_CALL)?;
        self.ir().store_at(alloca, opaque_ptr_ty.const_null())?;
        Ok(())
    }

    /// Emit one `axle_string_free` per owned-`AxleString` local
    /// registered by `lower_variable_decl`, innermost-first. Each slot
    /// is freed and nulled by [`Self::free_owned_ffi_slot`], so a later
    /// sweep of the same slot (another exit path, an enclosing loop)
    /// re-reads null and no-ops.
    /// Does not drain — the vec is read on every exit path; it's
    /// emptied by [`crate::hir_codegen::EmitFnCtx`]'s reset between fns.
    pub(in crate::hir_codegen) fn emit_owned_ffi_string_frees(
        &mut self,
    ) -> Result<(), CodegenError> {
        self.emit_owned_ffi_string_frees_above_depth(0)
    }

    /// Emit `axle_string_free` for every owned `AxleString` registered
    /// strictly above `floor`, innermost-first. Bounds the function-exit
    /// sweep to the entries pushed inside an enclosing loop body (the
    /// `break` / `continue` caller passes the loop's entry snapshot as
    /// `floor`); the function-exit path passes `0`. Each freed slot is
    /// nulled by [`Self::free_owned_ffi_slot`], so the entry stays in
    /// `owned_ffi_strings` but a later sweep that re-reaches it (the
    /// function-exit sweep after a loop body break, an outer loop's
    /// break/continue) re-reads null and no-ops.
    pub(in crate::hir_codegen) fn emit_owned_ffi_string_frees_above_depth(
        &mut self,
        floor: usize,
    ) -> Result<(), CodegenError> {
        let len = self.state.scopes.owned_ffi_strings.len();
        if len <= floor {
            return Ok(());
        }
        for i in (floor..len).rev() {
            let alloca = self.state.scopes.owned_ffi_strings[i];
            self.free_owned_ffi_slot(alloca)?;
        }
        Ok(())
    }

    /// Number of `finally` frames currently active. Snapshotted at
    /// loop / try-scope entry so abrupt-exit paths fire only the
    /// `finally` bodies of the constructs actually being left.
    pub(in crate::hir_codegen) fn current_finally_depth(&self) -> usize {
        self.state.scopes.finally_stack.len()
    }

    /// Snapshot the cleanup / ffi-string / finally depths in one
    /// place and push a [`LoopContext`] onto `loop_stack`. Both loop
    /// engines (`HirLoopBuilder::build` and `range::for_of_range`) enter
    /// a loop body through here so the floors that `break` /
    /// `continue` unwind against are captured identically — a missed
    /// field on one engine would silently skip that cleanup for a whole
    /// loop family. Returns the `ffi_string_depth` snapshot, which the
    /// caller reuses to free this iteration's owned strings before the
    /// back-edge.
    ///
    /// Every entry owes a matching pop, on the error path included — a frame
    /// left behind by a body that failed to lower would make the *next*
    /// function unwind against a loop that is not its own. The callers
    /// therefore capture `lower_block`'s result, pop, and only then `?`.
    pub(in crate::hir_codegen) fn push_loop_context(
        &mut self,
        continue_block: Block<'ctx>,
        break_block: Block<'ctx>,
        arena_mark: Option<Int<'ctx>>,
        arena_finalizer_mark: Option<Int<'ctx>>,
    ) -> usize {
        let cleanup_depth = self.current_cleanup_depth();
        let ffi_string_depth = self.state.scopes.owned_ffi_strings.len();
        let finally_depth = self.current_finally_depth();
        let caught_exception_depth = self.state.scopes.caught_exception_owners.len();
        self.state.scopes.loop_stack.push(LoopContext {
            continue_block,
            break_block,
            cleanup_depth,
            ffi_string_depth,
            finally_depth,
            caught_exception_depth,
            arena_mark,
            arena_finalizer_mark,
        });
        ffi_string_depth
    }

    /// Emit the `finally` body of every try-construct whose frame sits
    /// strictly above `floor`, innermost-first, before an abrupt
    /// control transfer (`return` / `break` / `continue` / `throw` out
    /// of a catch body) leaves those constructs. The normal-completion and
    /// rethrow paths each own a continuation of their own and lower the body
    /// through `exceptions::finally::RunnableFinally` instead — this helper
    /// covers only the paths that bypass those two.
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
            if let Err(e) = dispatch_stmt::lower_block(self, body) {
                result = Err(e);
                break;
            }
        }
        self.state.scopes.finally_stack.extend(detached);
        result
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirFunction, HirLocal, HirProgram, HirStmt, HirStmtKind, HirType,
        HirVariableDecl, LocalId,
    };

    use axle_codegen_kernel::ir::Context;

    use crate::hir_codegen::compile_hir_to_module;

    /// Build `fn f() { let s : String; }` where `s` is flagged
    /// `owns_ffi_string`, compile it, and return the emitted IR. The
    /// single local with no other control flow exercises the
    /// function-exit owned-FFI-string sweep exactly once.
    fn owned_ffi_string_exit_ir() -> String {
        let local = LocalId::new(0);
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local,
                name: "s".into(),
                ty: HirType::String,
                init: None,
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        );
        let ret = HirStmt::new(HirStmtKind::Return(None), Span::dummy());
        let owned_local = HirLocal {
            id: local,
            name: "s".into(),
            ty: HirType::String,
            owns_ffi_string: true,
            ..Default::default()
        };
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body: HirBlock::new(vec![decl, ret], Span::dummy()),
            locals: vec![owned_local],
            span: Span::dummy(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::new();
        let m =
            compile_hir_to_module(&hir, &ctx, "t").expect("owned-ffi-string function must compile");
        m.verify().expect("emitted module must verify");
        m.ir_text()
    }

    /// Regression for the nulling asymmetry between the function-exit
    /// sweep and the intra-loop sweep: the exit path must null the slot
    /// after freeing it, exactly as the break/continue path does. With
    /// both paths nulling, no slot reachable from two sweeps is ever
    /// freed twice — the double-free guarantee no longer rests on the
    /// runtime free happening to be null-idempotent.
    #[test]
    fn test_emit_owned_ffi_string_frees_exit_path_nulls_slot_after_free() {
        let ir = owned_ffi_string_exit_ir();
        assert!(
            ir.contains("axle_string_free"),
            "exit sweep must free the owned AxleString — IR was:\n{ir}"
        );
        // Two `store ptr null` are expected: the entry-block zero-init of
        // the slot (so an early exit frees a valid-or-null pointer) AND the
        // exit-sweep null after the free. Before the asymmetry fix the exit
        // sweep did NOT null, leaving exactly one (the zero-init). Counting
        // distinguishes the fix from the pre-existing zero-init store.
        let null_stores = ir.matches("store ptr null").count();
        assert!(
            null_stores >= 2,
            "exit sweep must null the slot after freeing it (symmetry with \
             the intra-loop sweep): expected the entry zero-init plus the \
             exit-sweep null, found {null_stores} `store ptr null` — IR was:\n{ir}"
        );
    }

    /// The unbounded sweep delegates to `_above_depth(0)`: an empty
    /// `owned_ffi_strings` emits no free and no null store. Guards the
    /// `len <= floor` early-return that subsumes the former
    /// `is_empty()` check.
    #[test]
    fn test_emit_owned_ffi_string_frees_empty_emits_nothing() {
        let ret = HirStmt::new(HirStmtKind::Return(None), Span::dummy());
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body: HirBlock::new(vec![ret], Span::dummy()),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::new();
        let m = compile_hir_to_module(&hir, &ctx, "t").expect("empty function must compile");
        m.verify().expect("emitted module must verify");
        let ir = m.ir_text();
        assert!(
            !ir.contains("axle_string_free"),
            "a function with no owned AxleStrings must emit no free — IR was:\n{ir}"
        );
    }
}
