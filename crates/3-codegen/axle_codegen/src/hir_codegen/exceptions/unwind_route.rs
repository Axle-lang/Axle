//! Where a taken post-call failure goes: into the enclosing `try` scope's
//! dispatch chain, or out of the frame.
//!
//! Entry: the guard is split and the builder sits in the cold arm. Exit: the
//! block is terminated by the scope's receive or by the propagation terminator.

use axle_common::abi::symbol;
use axle_hir::{HirStmt, UnwindReplay};

use axle_codegen_llvm_kernel::ir::{Int, Pointer};

use super::unwind::emit_unwind_propagation;
use crate::error::CodegenError;
use crate::hir_codegen::ctx::cache::block_cache_state::FailureSource;
use crate::hir_codegen::ctx::{PendingException, TryScope};
use crate::hir_codegen::runtime::returned;
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::hir_codegen::stmt::dispatcher;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

impl<'ctx> ProgramCodegen<'ctx, '_> {
    /// Hand the exception to the enclosing `try`'s dispatch chain — the same shape
    /// a direct in-scope `throw` takes through `TryScope::receive`.
    ///
    /// `replay.stmts` are the owned locals the `try` body declared and still holds at
    /// this site. Sema bounded them at the body's first scope, so the catch keeps
    /// everything declared before the `try`.
    ///
    /// `replay.withheld` is the rest of the frame's owned locals, owed only if the
    /// exception finds no handler and leaves: the site registers it and the
    /// exception carries the selector that names it ([`super::exit_release`]).
    pub(super) fn route_into_try_scope(
        &mut self,
        scope: TryScope<'ctx>,
        replay: UnwindReplay<'_>,
        failure: PendingException<'ctx>,
    ) -> Result<(), CodegenError> {
        // The `finally` of any construct abandoned between this call and the
        // target scope — a call in a catch body whose own try-scope was already
        // popped. A call in the try body is a no-op here: that finally runs
        // through the dispatch / rethrow blocks instead.
        self.emit_finallies_above_depth(scope.finally_depth)?;
        if self.current_block_is_terminated() {
            return Ok(());
        }
        self.emit_call_site_unwind_cleanups(replay.stmts)?;
        if self.current_block_is_terminated() {
            return Ok(());
        }

        // Cleanups registered *inside* the try body — above the try's snapshot
        // depth — so a polled exception bubbling up does not leak a
        // `synchronized` lock pushed within it.
        self.emit_cleanups_above_depth(scope.cleanup_depth)?;
        // A raising call in a catch body abandons the handlers inside this try, so
        // their caught objects are released; the scope's floor keeps a handler's
        // object that the routing call is *inside* of.
        self.emit_caught_exception_frees_above_depth(scope.caught_exception_depth)?;
        let exception = PendingException {
            exit_release: self.register_exit_release(replay.withheld)?,
            ..failure
        };
        scope.receive(self, exception)
    }

    /// No enclosing try-scope: run every active `finally` with the thread-local
    /// already cleared, release the owned locals live at this call site, re-arm
    /// the exception and hand it to the caller's own poll — or abort, in `main`.
    pub(super) fn propagate_out_of_frame(
        &mut self,
        unwind_cleanups: &[HirStmt],
        failure: PendingException<'ctx>,
    ) -> Result<(), CodegenError> {
        self.emit_finallies_above_depth(0)?;

        if !self.current_block_is_terminated() {
            // Re-run the owned-local scope-exit cleanups sema stamped for this call:
            // this synthesised edge bypasses the statement list, so without them every
            // owned local in the frame leaks. Sound against a double free — the edge
            // propagates OUT of the frame, so the normal-path decrements never run.
            self.emit_call_site_unwind_cleanups(unwind_cleanups)?;
        }

        if !self.current_block_is_terminated() {
            // Re-stash into the runtime thread-local — cleared above so the
            // finallies ran clean — right before the propagation terminator hands
            // control back to the caller's poll.
            emit_unwind_propagation(self, failure.object, failure.class_id)?;
        }
        Ok(())
    }

    /// The pending failure as SSA values, from wherever `source` keeps it.
    ///
    /// A record is read in place: the runtime slot was never armed on that path, so
    /// there is nothing to clear before a `finally` runs.
    pub(super) fn take_failure(
        &mut self,
        source: FailureSource,
    ) -> Result<(Pointer<'ctx>, Int<'ctx>), CodegenError> {
        match source {
            FailureSource::RuntimeSlot => self.take_exception_into_ssa(),
            FailureSource::Record => {
                let record = self.failure_record()?;
                self.read_failure_record(record)
            }
        }
    }

    /// Take the pending exception out of the runtime thread-local into SSA
    /// values: read `CURRENT_EXCEPTION_CLASS_ID` (non-clearing) then
    /// `TAKE_EXCEPTION` (clears both runtime slots). After this call the
    /// thread-local is empty, so any `finally` body lowered next cannot
    /// re-observe the in-flight exception through its own post-call poll.
    /// The returned `(ptr, class_id)` carry the exception for the dispatch
    /// chain or a re-stash before frame-by-frame propagation.
    pub(super) fn take_exception_into_ssa(
        &mut self,
    ) -> Result<(Pointer<'ctx>, Int<'ctx>), CodegenError> {
        let class_id = RuntimeCall::new(self, symbol::CURRENT_EXCEPTION_CLASS_ID)
            .build_basic(labels::LL_CLASS_ID_LOAD_CALL)?;
        let class_val = returned::narrow::<Int>(class_id, symbol::CURRENT_EXCEPTION_CLASS_ID)?;
        let taken = RuntimeCall::new(self, symbol::TAKE_EXCEPTION)
            .build_basic(labels::LL_TAKE_EXCEPTION_CALL)?;
        let ptr_val = returned::narrow::<Pointer>(taken, symbol::TAKE_EXCEPTION)?;
        Ok((ptr_val, class_val))
    }

    /// Re-emit the owned-local scope-exit cleanups sema stamped for the
    /// throwing site, in LIFO drop order, on the post-call unwind edge. An
    /// empty list (nothing owned at that point) is a no-op.
    pub(super) fn emit_call_site_unwind_cleanups(
        &mut self,
        stmts: &[HirStmt],
    ) -> Result<(), CodegenError> {
        for stmt in stmts {
            dispatcher::lower(self, stmt)?;
            if self.current_block_is_terminated() {
                break;
            }
        }
        Ok(())
    }
}
