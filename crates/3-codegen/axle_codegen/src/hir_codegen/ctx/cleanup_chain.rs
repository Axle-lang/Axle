//! Cleanup-stack and defer-stack flushing on function-exit terminators.
//!
//! `synchronized` mutex unlocks live on `state.scopes.cleanup_stack`;
//! `defer { stmt }` payloads on `state.scopes.defer_stack`. Both stacks
//! must drain before any function-exit terminator (`return` /
//! `throw`) so resources are released in source order.

use super::cleanup;
use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::hir_codegen::dispatch_stmt;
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
    fn free_owned_ffi_slot(
        &mut self,
        alloca: inkwell::values::PointerValue<'ctx>,
    ) -> Result<(), CodegenError> {
        use super::llvm_helpers::BasicValueExt;
        let opaque_ptr_ty = self.opaque_ptr_type();
        let buf = self
            .ir()
            .load(opaque_ptr_ty, alloca, crate::labels::LL_FFI_STR_PTR)?;
        let buf_ptr = buf.expect_pointer("ffi_string_free")?;
        RuntimeCall::new(
            self,
            axle_common::abi::symbol::STRING_FREE,
            RuntimeReturn::Void,
        )
        .arg_ptr(buf_ptr)
        .build(crate::labels::LL_FFI_STR_FREE_CALL)?;
        self.ir().store(alloca, opaque_ptr_ty.const_null())?;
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

    /// Emit every deferred statement registered in the current function
    /// frame, in LIFO order, at one function-exit site.
    ///
    /// **The frame survives the emission**, because a body has one frame
    /// and as many exits as it has `return`s, `throw`s and a
    /// fall-through, and `defer` means *every* exit runs it. Draining
    /// here would let the first exit emitted claim the frame and leave
    /// every later one with nothing — the release silently skipped on
    /// the path the source most often takes, since a guard clause is
    /// usually written before the main return.
    ///
    /// It is held aside rather than iterated in place for two reasons at
    /// once. A deferred body may re-enter this function — `defer
    /// return;` lowers through `lower_return` → `emit_function_exit` →
    /// here — and an empty frame is what stops that recursion. And
    /// lowering needs `&mut self`, which a live borrow of the frame
    /// would forbid. Anything a deferred body registers on the way
    /// through is kept and stacked on top, so it fires first at the next
    /// exit, as LIFO says it should.
    ///
    /// This is the same non-draining contract as
    /// [`Self::emit_pending_cleanups`] and
    /// [`Self::emit_owned_ffi_string_frees`]: every exit path reads the
    /// stack, and the frame itself is popped by `functions::emit_body`
    /// when the function is done.
    pub(in crate::hir_codegen) fn flush_pending_defers(&mut self) -> Result<(), CodegenError> {
        let Some(mut frame) = self.state.scopes.defer_stack.last_mut().map(std::mem::take) else {
            return Ok(());
        };
        let mut result = Ok(());
        for stmt in frame.iter().rev() {
            // A deferred body that terminates the block (`defer return;`,
            // `defer { …; return; }`, `defer break;` inside a loop)
            // supersedes the source-earlier defers: nothing more may be
            // emitted into a sealed block. Symmetric with the
            // terminate-guard in `emit_finallies_above_depth` and the
            // documented "an abrupt finally supersedes the in-flight
            // transfer" semantics. Without it the next step would emit
            // instructions after a terminator → malformed IR.
            if self.current_block_is_terminated() {
                break;
            }
            if let Err(e) = dispatch_stmt::lower(self, stmt) {
                result = Err(e);
                break;
            }
        }
        if let Some(slot) = self.state.scopes.defer_stack.last_mut() {
            let registered_during_flush = std::mem::take(slot);
            frame.extend(registered_during_flush);
            *slot = frame;
        }
        result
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
    ///
    /// This one **does** drain, and the asymmetry with
    /// [`Self::flush_pending_defers`] is the point: `break` / `continue`
    /// leave the loop body for good, so the statements registered inside
    /// it run here — and must not run a second time at the function exit
    /// that follows. The exit flush answers "every exit runs every
    /// pending defer"; this one answers "this scope is over, its defers
    /// are spent".
    pub(in crate::hir_codegen) fn flush_pending_defers_above_depth(
        &mut self,
        floor: usize,
    ) -> Result<(), CodegenError> {
        loop {
            // A deferred body that terminates the block supersedes the
            // remaining defers — see `flush_pending_defers` for the full
            // rationale. Guard before popping so a `defer return;` does
            // not push instructions past the terminator it just emitted.
            if self.current_block_is_terminated() {
                return Ok(());
            }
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
            if let Err(e) = dispatch_stmt::lower(self, &stmt) {
                if let Some(frame) = self.state.scopes.defer_stack.last_mut() {
                    frame.push(stmt);
                }
                return Err(e);
            }
        }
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

    /// Snapshot the four cleanup/defer/ffi-string/finally depths in one
    /// place and push a [`LoopContext`] onto `loop_stack`. Both loop
    /// engines (`HirLoopBuilder::build` and `range::for_of_range`) enter
    /// a loop body through here so the four floors that `break` /
    /// `continue` unwind against are captured identically — a missed
    /// field on one engine would silently skip that cleanup for a whole
    /// loop family. Returns the `ffi_string_depth` snapshot, which the
    /// caller reuses to free this iteration's owned strings before the
    /// back-edge.
    pub(in crate::hir_codegen) fn push_loop_context(
        &mut self,
        continue_block: inkwell::basic_block::BasicBlock<'ctx>,
        break_block: inkwell::basic_block::BasicBlock<'ctx>,
        arena_mark: Option<inkwell::values::IntValue<'ctx>>,
        arena_finalizer_mark: Option<inkwell::values::IntValue<'ctx>>,
    ) -> usize {
        let cleanup_depth = self.current_cleanup_depth();
        let defer_depth = self.current_defer_depth();
        let ffi_string_depth = self.state.scopes.owned_ffi_strings.len();
        let finally_depth = self.current_finally_depth();
        self.state
            .scopes
            .loop_stack
            .push(crate::hir_codegen::LoopContext {
                continue_block,
                break_block,
                cleanup_depth,
                defer_depth,
                ffi_string_depth,
                finally_depth,
                arena_mark,
                arena_finalizer_mark,
            });
        ffi_string_depth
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
    use crate::hir_codegen::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirFunction, HirLocal, HirProgram, HirStmt, HirStmtKind, HirType,
        HirVariableDecl, LocalId,
    };
    use inkwell::context::Context;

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
                mutability: axle_common::Mutability::Mutable,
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
        let ctx = Context::create();
        let m =
            compile_hir_to_module(&hir, &ctx, "t").expect("owned-ffi-string function must compile");
        m.verify().expect("emitted module must verify");
        m.print_to_string().to_string()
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
        let ctx = Context::create();
        let m = compile_hir_to_module(&hir, &ctx, "t").expect("empty function must compile");
        m.verify().expect("emitted module must verify");
        let ir = m.print_to_string().to_string();
        assert!(
            !ir.contains("axle_string_free"),
            "a function with no owned AxleStrings must emit no free — IR was:\n{ir}"
        );
    }
}
