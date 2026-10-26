//! Cleanup-stack flushing on function-exit terminators.
//!
//! `synchronized` unlocks live on `state.scopes.cleanup_stack` and owned FFI
//! string buffers on `state.scopes.owned_ffi_strings`; both drain before any
//! function-exit terminator so resources release in source order.
//!
//! Caught-exception objects ([`CaughtExceptionOwner`](super::CaughtExceptionOwner))
//! are the exception: a rethrow re-stashes the pointer instead of releasing it
//! (sema's `binding_owned` is `false` there, so no owner is pushed). Every other
//! throw edge sweeps them against a floor: `0` when the exception leaves the
//! frame (`cleanup::steps::emit`), or the target `try`'s
//! `caught_exception_depth` when it routes to an enclosing scope.

use axle_common::abi::symbol;

use axle_codegen_kernel::ir::{Addr, Block, Int};

use super::{cleanup, ProgramCodegen};
use crate::error::CodegenError;
use crate::hir_codegen::runtime::call_builder::RuntimeCall;
use crate::hir_codegen::{dispatch_stmt, LoopContext};
use crate::labels;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Emit every pending [`Cleanup`] before a function-exit terminator, top to
    /// bottom. Frames stay in place so `lower_synchronized` can still pop on a
    /// normal exit; its `current_block_is_terminated` guard avoids a double
    /// emission.
    pub(in crate::hir_codegen) fn emit_pending_cleanups(&mut self) -> Result<(), CodegenError> {
        self.emit_cleanups_above_depth(0)
    }

    /// The [`Cleanup`] entries pending across every frame, snapshotted at
    /// try-scope push so unwind paths emit only those registered *inside* the
    /// try body.
    pub(in crate::hir_codegen) fn current_cleanup_depth(&self) -> usize {
        self.state
            .scopes
            .cleanup_stack
            .iter()
            .map(|f| f.len())
            .sum()
    }

    /// Emit the pending cleanups **strictly above** `target_depth`, those
    /// registered after the matching scope was pushed. An unwind routed to a
    /// try-scope still inside an outer `synchronized` must leave that one: it
    /// fires on its own fall-through or a later unwind, and emitting it here
    /// double-unlocks.
    pub(in crate::hir_codegen) fn emit_cleanups_above_depth(
        &mut self,
        target_depth: usize,
    ) -> Result<(), CodegenError> {
        let mut to_emit = self.current_cleanup_depth().saturating_sub(target_depth);
        if to_emit == 0 {
            return Ok(());
        }
        // `Cleanup` is `Copy`: reading by index avoids cloning the stack to
        // dodge the borrow `emit_cleanup(self, …)` would hold.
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

    /// Free one owned-`AxleString` slot: load the buffer, hand it to the
    /// runtime free, null the slot. The null-store is load-bearing: one
    /// `owned_ffi_strings` entry is visible to several exit paths (the
    /// function-exit sweep, an enclosing loop's break/continue sweep), and
    /// nulling makes a second sweep a no-op without relying on the runtime free
    /// being idempotent. A loop re-entry re-initialises the slot through the
    /// declaration's zero-init.
    fn free_owned_ffi_slot(&mut self, alloca: Addr<'ctx>) -> Result<(), CodegenError> {
        let opaque_ptr_ty = self.pointer_type();
        let buf_ptr = self.ir().load_ptr_at(alloca, labels::LL_FFI_STR_PTR)?;
        RuntimeCall::new(self, symbol::STRING_FREE)
            .arg(buf_ptr)
            .build(labels::LL_FFI_STR_FREE_CALL)?;
        self.ir().store_at(alloca, opaque_ptr_ty.const_null())?;
        Ok(())
    }

    /// One `axle_string_free` per owned-`AxleString` local registered by
    /// `lower_variable_decl`, innermost-first, each through
    /// [`Self::free_owned_ffi_slot`]. Does not drain: every exit path reads the
    /// vec, and [`crate::hir_codegen::EmitFnCtx`]'s reset empties it.
    pub(in crate::hir_codegen) fn emit_owned_ffi_string_frees(
        &mut self,
    ) -> Result<(), CodegenError> {
        self.emit_owned_ffi_string_frees_above_depth(0)
    }

    /// [`Self::emit_owned_ffi_string_frees`] for the entries strictly above
    /// `floor`: `break` / `continue` pass the loop's entry snapshot, the
    /// function exit `0`. A freed entry stays in the vec, nulled, so a later
    /// sweep that reaches it again is a no-op.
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

    /// The active `finally` frames, snapshotted at loop / try-scope entry so an
    /// abrupt exit fires only the bodies of the constructs it leaves.
    pub(in crate::hir_codegen) fn current_finally_depth(&self) -> usize {
        self.state.scopes.finally_stack.len()
    }

    /// Snapshot the unwind depths and push a [`LoopContext`]. Both loop engines
    /// (`HirLoopBuilder::build`, `range::for_of_range`) enter a body through
    /// here so the floors `break` / `continue` unwind against are captured
    /// identically. Returns the `ffi_string_depth`, which the caller reuses to
    /// free the iteration's owned strings before the back-edge.
    ///
    /// Every entry owes a pop, the error path included: a frame left by a body
    /// that failed to lower would make the *next* function unwind against a loop
    /// not its own. Callers capture `lower_block`'s result, pop, then `?`.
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

    /// Emit the `finally` body of every try-construct strictly above `floor`,
    /// innermost-first, before an abrupt transfer (`return` / `break` /
    /// `continue` / `throw` out of a catch body). The normal-completion and
    /// rethrow paths lower the body through
    /// `exceptions::finally::RunnableFinally` instead.
    ///
    /// The frames are detached during the emission, so a `return` / `throw`
    /// *inside* a `finally` sees only the constructs below `floor`: no
    /// unbounded recursion on `try { return } finally { return }`, and a
    /// `finally` that exits abruptly supersedes the in-flight transfer, the
    /// remaining finallies and the caller's terminator being skipped by the
    /// `current_block_is_terminated` guard.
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

    /// The function-exit sweep nulls the slot after freeing it, as the
    /// break/continue sweep does, so a slot reachable from two sweeps is never
    /// freed twice whether or not the runtime free is idempotent.
    #[test]
    fn test_emit_owned_ffi_string_frees_exit_path_nulls_slot_after_free() {
        let ir = owned_ffi_string_exit_ir();
        assert!(
            ir.contains("axle_string_free"),
            "exit sweep must free the owned AxleString — IR was:\n{ir}"
        );
        // Two `store ptr null`: the entry-block zero-init (so an early exit
        // frees a valid-or-null pointer) and the exit-sweep null after the free.
        let null_stores = ir.matches("store ptr null").count();
        assert!(
            null_stores >= 2,
            "exit sweep must null the slot after freeing it (symmetry with \
             the intra-loop sweep): expected the entry zero-init plus the \
             exit-sweep null, found {null_stores} `store ptr null` — IR was:\n{ir}"
        );
    }

    /// The unbounded sweep delegates to `_above_depth(0)`: an empty
    /// `owned_ffi_strings` emits no free and no null store.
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
