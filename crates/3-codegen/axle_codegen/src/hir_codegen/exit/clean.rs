//! Canonical function-exit emission.
//!
//! Every clean function-exit path (explicit `return`, implicit tail expression,
//! and the fallback terminator when a body falls off the end) reaches the one
//! door [`ProgramCodegen::emit_function_exit`]: the `finally` bodies being left,
//! then the ordered chain in
//! [`cleanup::steps`](crate::hir_codegen::ctx::cleanup::steps), the same list
//! the throw path runs, then the terminator.
//!
//! ### Why one funnel
//!
//! With one call per exit site, a site left out is neither a compile error nor
//! a failing test: the function returns with a resource still live and a later
//! read sees it. One door makes the step impossible to forget and leaves the
//! *order* to one list.
//!
//! ### What is deliberately outside
//!
//! A source `defer` is not a step here (drop insertion owns its schedule and has
//! already written the body into the HIR, LIFO with the scope's releases), and
//! neither `Throw` nor `unreachable` is in [`ExitReason`]: LLVM already treats
//! them as an escape. The chain's order and both exclusions are in the
//! control-flow page.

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
use crate::labels;

/// The source shape of a clean exit that [`ProgramCodegen::emit_function_exit`]
/// terminates.
pub(in crate::hir_codegen) enum ExitReason<'ctx> {
    /// Explicit `return` / `return expr`; the fall-through terminator of a body
    /// that never returned is a `Return { value: None }`.
    Return { value: Option<Value<'ctx>> },
    /// Implicit tail expression in a non-Unit function; terminates like
    /// `Return { value: Some(value) }`, kept distinct so the call site names the
    /// source shape.
    TailExpr { value: Value<'ctx> },
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Emits the function-exit sequence for `reason`; the module docs give the
    /// order.
    pub(in crate::hir_codegen) fn emit_function_exit(
        &mut self,
        reason: ExitReason<'ctx>,
    ) -> Result<(), CodegenError> {
        // A sealed block must not take another terminator; a nested early exit
        // inside a control-flow tail can slip past the callers' own gate.
        if self.current_block_is_terminated() {
            return Ok(());
        }
        // A `return` inside `try { … } finally { … }` runs the finally on its way
        // out; a finally that itself returns / throws supersedes this return.
        self.emit_finallies_above_depth(0)?;
        if self.current_block_is_terminated() {
            return Ok(());
        }
        // The throw path runs the same list, so the two cannot disagree on order.
        cleanup::steps::emit(self)?;

        // After the cleanups and the arena rewind, which are this function's
        // cost too; earlier, the hook would credit them to the caller. Emits
        // nothing outside a profiling build.
        prof_hooks::emit_exit(self)?;

        // Closes every alloca lifetime registered during body emission; taking
        // the vec keeps `ScopeStacks::assert_clean` true.
        let slots = mem::take(&mut self.state.scopes.lifetime_slots);
        for slot in slots {
            lifetime::emit_end(self.context, &self.mcg.module, self.ir(), slot)?;
        }

        // Sema's `return_widening` brings `Some(v)` / `TailExpr` to the right
        // width; the only zero-substitution is `return;` against a non-Unit slot
        // (a promoted `void main`).
        let value = match reason {
            ExitReason::Return { value } => value,
            ExitReason::TailExpr { value } => Some(value),
        };
        let value = if self.signature_returns_nothing() {
            None
        } else {
            value
        };
        let valued = match value {
            Some(v) => {
                // A coroutine resume returns through the uniform i64 machine ABI,
                // widened as the spawn thunk does; the await side narrows.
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

    /// Emits `ret v` for ordinary functions and `call __axle_exit(v);
    /// unreachable` for `main()`. Returning from `main` enters the C runtime's
    /// exit sequence, whose static destructors race OS thread teardown on Windows
    /// and can block for good; `__axle_exit` leaves through libc's `exit`. Every
    /// Axle stream has already flushed at the write, so nothing is lost.
    fn emit_valued_terminator(&mut self, v: Value<'ctx>) -> Result<(), CodegenError> {
        if self.current_fn_is_main() {
            // `__axle_exit(i32)`: a width mismatch would otherwise surface only
            // at module verification.
            let code = v
                .as_int()
                .filter(|iv| iv.bits() == 32)
                .ok_or_else(|| internal_err(msg::EXIT_CODE_NOT_I32))?;
            let exit_fn = self.declare_runtime(symbol::EXIT)?;
            self.ir()
                .call(exit_fn, &CallArgs::new().and(code), labels::LL_NOOP)?;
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

    /// Whether the current function is the program entry point, which exits
    /// through `__axle_exit` instead of `ret`.
    fn current_fn_is_main(&self) -> bool {
        self.current_fn().is_some_and(|f| f.is_program_entry())
    }

    /// Gives a returned value the representation the signature declares.
    ///
    /// Sema lowers a returned value against the declared return type, so a
    /// `T | null` return arrives as the tagged `{ i1, T }` struct already; any
    /// other shape is refused.
    ///
    /// An enum needs nothing here: every expression that produces one produces
    /// it in the enum's own layout (see `aggregates::scoped_path`).
    fn coerce_return_value(&self, v: Value<'ctx>) -> Result<Value<'ctx>, CodegenError> {
        let Some(f) = self.current_fn() else {
            return Ok(v);
        };
        let ret_ty = read::function::return_type(f);
        nullable::expect_slot_shape(self, ret_ty, v)
    }

    /// The logical return type when the current function is an async resume
    /// machine (sema stamped `async_frame`), whose valued returns widen to the
    /// i64 machine ABI.
    fn async_resume_logical_ty(&self) -> Option<HirType> {
        let f = self.current_fn()?;
        read::function::async_frame(f)?;
        Some(read::function::return_type(f).clone())
    }

    /// Whether the current function is declared `void` and returns through
    /// `ret void`: a value handed to it (`return bump();`, a self-call sema left
    /// in `Return` position) is a call evaluated for its effect and has nothing
    /// to give back. An async resume machine is excluded, it answers through the
    /// uniform i64 ABI.
    fn signature_returns_nothing(&self) -> bool {
        let Some(f) = self.current_fn() else {
            return false;
        };
        let declared_unit = matches!(read::function::return_type(f), HirType::Unit);
        let effective_unit = matches!(read::function::effective_return_type(f), HirType::Unit);
        declared_unit && effective_unit && self.async_resume_logical_ty().is_none()
    }

    /// The zero of the effective return type when `return;` meets a non-Unit
    /// return slot; a `void main` promoted to `i32 main` is the only production
    /// shape. `None` for a Unit function (`ret void`) and when no current
    /// function is set (fuzz / test fixtures).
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
