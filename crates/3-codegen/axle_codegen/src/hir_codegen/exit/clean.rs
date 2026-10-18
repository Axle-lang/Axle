//! Canonical function-exit emission.
//!
//! Every clean function-exit path — explicit `return`, implicit tail
//! expression, and the fallback terminator when a body falls off the end —
//! reaches the one door [`ProgramCodegen::emit_function_exit`]: the `finally`
//! bodies being left, then the ordered chain in
//! [`cleanup::steps`](crate::hir_codegen::ctx::cleanup::steps) — the same list
//! the throw path runs — then the terminator.
//!
//! ### Why one funnel
//!
//! Hand-written, the cleanup step is one call per exit site, enumerated from
//! memory — and a site left out is neither a compile error nor a failing test:
//! the function returns with a resource still live and a later read sees it.
//! Routing every site through one door makes the step impossible to forget here,
//! and leaves the *order* to one list rather than to each door restating it.
//!
//! ### What is deliberately outside
//!
//! A source `defer` is not a step here (drop insertion owns its schedule and has
//! already written the body into the HIR, LIFO with the scope's releases), and
//! neither `Throw` nor `unreachable` is in [`ExitReason`] — they are terminators
//! LLVM already treats as an escape. The chain's order and both exclusions are
//! in the control-flow page.
//!
//! [`ExitReason`] names the three clean exits — an explicit `Return`, a tail
//! expression, and the fall-through terminator a body without one gets — so the
//! chain orders its steps per reason and every caller passes the right one.

use std::mem;

use axle_common::abi::symbol;
use axle_hir::HirType;

use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::ir::Value;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::concurrency::widen_value_to_i64;
use crate::hir_codegen::ctx::cleanup;
use crate::hir_codegen::exit::FailureTag;
use crate::hir_codegen::functions::prof_hooks;
use crate::hir_codegen::nullable;
use crate::hir_codegen::optimization::lifetime;
use crate::hir_codegen::read;
use crate::hir_codegen::ProgramCodegen;

/// Discriminator for the two clean-exit shapes
/// [`ProgramCodegen::emit_function_exit`] knows how to terminate.
pub(in crate::hir_codegen) enum ExitReason<'ctx> {
    /// Explicit `return` / `return expr`.
    Return { value: Option<Value<'ctx>> },
    /// Implicit tail expression in a non-Unit function — same
    /// terminator as `Return { Some(value) }` semantically; kept
    /// distinct so reading the call site says exactly which source
    /// shape produced the exit.
    TailExpr { value: Value<'ctx> },
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Emit the function-exit sequence for `reason`. See module-level
    /// docs for the order of operations.
    pub(in crate::hir_codegen) fn emit_function_exit(
        &mut self,
        reason: ExitReason<'ctx>,
    ) -> Result<(), CodegenError> {
        // Idempotent guard: a sealed block must not take another terminator
        // (the verifier rejects one mid-block). Most callers gate via
        // `current_block_is_terminated`, but a nested early-exit inside a
        // control-flow tail can sneak past the outer gate.
        if self.current_block_is_terminated() {
            return Ok(());
        }
        // Run every active `finally` body before the clean-exit chain:
        // a `return` inside a `try { … } finally { … }` must run the
        // finally on its way out. A finally that itself returns / throws
        // terminates the block and supersedes this return.
        self.emit_finallies_above_depth(0)?;
        if self.current_block_is_terminated() {
            return Ok(());
        }
        // Canonical clean-exit chain — the one ordered list in
        // `ctx::cleanup::steps`, which the throw path runs too, so the two
        // cannot come to disagree about the order.
        cleanup::steps::emit(self)?;

        // The profiler's exit hook, after the cleanups and the arena rewind:
        // those are this function's cost too, and a hook that ran before them
        // would credit them to the caller. Emits nothing unless this is a
        // profiling build.
        prof_hooks::emit_exit(self)?;

        // Close every alloca lifetime registered during body emission.
        // `mem::take` empties the vec so `ScopeStacks::assert_clean` holds — a
        // leftover slot would surface as a leak panic in the next `EmitFnCtx::new`.
        let slots = mem::take(&mut self.state.scopes.lifetime_slots);
        for slot in slots {
            lifetime::emit_end(self.context, &self.mcg.module, self.ir(), slot)?;
        }

        // Source-side widening (`return EXPR` against an `i64` slot) is handled
        // by sema's `transforms::return_widening`, so `Some(v)` / `TailExpr`
        // arrive at the right LLVM width; the only zero-substitution left is
        // `return;` against a non-Unit slot (a promoted `void main`).
        let value = match reason {
            ExitReason::Return { value } => value,
            ExitReason::TailExpr { value } => Some(value),
        };
        let valued = match value {
            Some(v) => {
                // A coroutine resume returns through the uniform i64 machine
                // ABI: widen the logical `T` as the spawn thunk does (the pump
                // narrows on the await side). Sema stamped the machine.
                Some(match self.async_resume_logical_ty() {
                    Some(ty) => widen_value_to_i64(self, Some(v), &ty)?.into(),
                    None => self.coerce_return_value(v)?,
                })
            }
            None => self.zero_for_promoted_return()?,
        };
        match valued {
            Some(v) => self.emit_valued_terminator(v)?,
            None => {
                if self.current_fn_takes_failure_slot() {
                    return self.emit_tagged_return(FailureTag::Answered, None);
                }
                self.ir().ret(None)?;
            }
        }
        Ok(())
    }

    /// Emit `ret v` for ordinary functions; `call __axle_exit(v); unreachable`
    /// for `main()`. Returning from `main` hands control to the C runtime's
    /// exit sequence, which runs static destructors — and on Windows those race
    /// OS thread teardown and can block for good. `__axle_exit` leaves through
    /// libc's `exit` directly, bypassing it; every Axle stream has already
    /// flushed at the write, so nothing is lost by not unwinding.
    fn emit_valued_terminator(&mut self, v: Value<'ctx>) -> Result<(), CodegenError> {
        if self.current_fn_is_main() {
            // `__axle_exit(i32)`: sema types main's effective return as i32,
            // so the value must already be an i32. Guard rather than trust
            // the caller — a width mismatch would otherwise surface only at
            // module-verify, not at this call site.
            let code = v
                .as_int()
                .filter(|iv| iv.bits() == 32)
                .ok_or_else(|| internal_err(msg::EXIT_CODE_NOT_I32))?;
            let exit_fn = self.declare_runtime(symbol::EXIT)?;
            self.ir().call(exit_fn, &CallArgs::new().and(code), "")?;
            self.ir().unreachable()?;
        } else if self.current_fn_takes_failure_slot() {
            // The entry point is the one function outside the transport: it is
            // never tagged, so this arm and the one above are disjoint.
            self.emit_tagged_return(FailureTag::Answered, Some(v))?;
        } else {
            self.ir().ret(Some(v))?;
        }
        Ok(())
    }

    /// `true` when the current function is the program entry point
    /// (`main`). Used to choose `__axle_exit` over `ret i32` so the
    /// C-runtime exit sequence never runs (see inline comment above).
    fn current_fn_is_main(&self) -> bool {
        self.current_fn()
            .map(|f| f.is_program_entry())
            .unwrap_or(false)
    }

    /// Give a returned value the representation the signature declares.
    ///
    /// A `T | null` value-primitive return widens a non-null `T` (or the
    /// `null` literal) into the tagged `{ i1, T }` struct the signature
    /// declares — `HashMap.get : V | null` returns either.
    ///
    /// An enum needs nothing here: every expression that produces one produces
    /// it in the enum's own layout, so the return slot receives the shape it
    /// declares without asking. That is a property of the producers, not of
    /// this site — see `aggregates::scoped_path`.
    fn coerce_return_value(&self, v: Value<'ctx>) -> Result<Value<'ctx>, CodegenError> {
        let Some(f) = self.current_fn() else {
            return Ok(v);
        };
        let ret_ty = read::function::return_type(f);
        nullable::coerce_nullable_boundary(self, ret_ty, v)
    }

    /// `Some(return_type)` when the current function is an async
    /// resume machine (`async_frame` stamped by sema) — its valued
    /// returns widen to the i64 machine ABI.
    fn async_resume_logical_ty(&self) -> Option<HirType> {
        let f = self.current_fn()?;
        read::function::async_frame(f)?;
        Some(read::function::return_type(f).clone())
    }

    /// The canonical zero of the current function's effective return
    /// type when source-level `return;` (no value) meets a non-Unit
    /// LLVM return slot — `void main` promoted to `i32 main` is the
    /// only shape that lands here in production code. Returns `None`
    /// for true Unit-returning functions (which terminate as
    /// `ret void`) and for missing / out-of-range `current_fn_id`
    /// (fuzz / test fixture edge cases).
    fn zero_for_promoted_return(&mut self) -> Result<Option<Value<'ctx>>, CodegenError> {
        let Some(f) = self.current_fn() else {
            return Ok(None);
        };
        if matches!(read::function::effective_return_type(f), HirType::Unit) {
            return Ok(None);
        }
        let ty = self
            .mcg
            .type_mapper
            .map(read::function::effective_return_type(f))?;
        Ok(Some(self.zero_of(ty)))
    }
}
