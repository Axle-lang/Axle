//! Canonical function-exit emission.
//!
//! Every clean function-exit path — explicit `return`, implicit
//! tail expression, and the fallback terminator inserted when a
//! body falls off the end — runs the same ordered chain:
//!
//!   1. [`ProgramCodegen::flush_pending_defers`]   (LIFO over defer_stack)
//!   2. [`ProgramCodegen::emit_pending_cleanups`]   (synchronized unlocks, …)
//!   3. [`super::functions::emit_arena_reset_if_used`]
//!   4. terminator (`ret <value>` / `ret void`)
//!
//! Routing every site through [`ProgramCodegen::emit_function_exit`]
//! makes step 2 impossible to forget: a tail-expression path that
//! emitted its own terminator could otherwise skip
//! `emit_pending_cleanups`. That skip is unreachable while
//! `Synchronized` is always a stmt, never an expr, but the single
//! exit funnel guards against a regression should a construct ever
//! push a cleanup frame in expression position.
//!
//! `Throw` is **not** routed through here. The unwind chain
//! ([`super::ctx::cleanup::unwind_chain::run`]) uses the same
//! defers → cleanups → arena_reset order as this clean-exit chain,
//! but the throw site still needs to branch on try-scope presence
//! (dispatch vs propagate) before emitting the chain — folding it
//! into [`ExitReason`] would obscure that branch without removing
//! it, so the two helpers stay separate.
//!
//! `unreachable` (used for sema-bug fall-through paths where no
//! clean exit is possible) is also not in [`ExitReason`] — those
//! call sites emit `cg.mcg.builder.build_unreachable()` directly. None
//! of the clean-exit chain runs in that case (defers / cleanups /
//! arena_reset would themselves be unreachable), so funnelling them
//! through this dispatcher would only add a no-op branch.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::concurrency::widen_value_to_i64;
use crate::hir_codegen::functions;
use crate::hir_codegen::optimization::lifetime;
use crate::hir_codegen::ProgramCodegen;
use axle_common::abi::{fn_name, symbol};
use axle_hir::HirType;
use inkwell::values::BasicValueEnum;

/// Discriminator for the two clean-exit shapes
/// [`ProgramCodegen::emit_function_exit`] knows how to terminate.
pub(in crate::hir_codegen) enum ExitReason<'ctx> {
    /// Explicit `return` / `return expr`.
    Return { value: Option<BasicValueEnum<'ctx>> },
    /// Implicit tail expression in a non-Unit function — same
    /// terminator as `Return { Some(value) }` semantically; kept
    /// distinct so reading the call site says exactly which source
    /// shape produced the exit.
    TailExpr { value: BasicValueEnum<'ctx> },
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Emit the function-exit sequence for `reason`. See module-level
    /// docs for the order of operations.
    pub(in crate::hir_codegen) fn emit_function_exit(
        &mut self,
        reason: ExitReason<'ctx>,
    ) -> Result<(), CodegenError> {
        // Idempotent guard: if the current insertion block is
        // already sealed by a terminator, don't pile on another one.
        // The verifier rejects "Terminator found in the middle of a
        // basic block!" when codegen emits e.g. an explicit `return`
        // and the fall-off `emit_default_return` both fire — most
        // callers gate via `current_block_is_terminated`, but a
        // mutation that nests an early-exit inside a control-flow
        // tail can sneak past the outer gate. Centralising the check
        // here costs one branch and makes the contract impossible to
        // bypass.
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
        // Canonical clean-exit chain — defers first (they may read
        // bindings the cleanup chain is about to invalidate), then
        // synchronized unlocks, then the per-function arena reset.
        self.flush_pending_defers()?;
        self.emit_pending_cleanups()?;
        self.emit_owned_ffi_string_frees()?;
        functions::emit_arena_reset_if_used(self)?;

        // Close every alloca lifetime registered during body emission.
        // `mem::take` empties the vec so the
        // [`super::ctx::ScopeStacks::assert_clean`] post-condition holds
        // — a leftover slot would surface here as an "lifetime_slots
        // leaked across functions" panic in the next `EmitFnCtx::new`.
        let slots = std::mem::take(&mut self.state.scopes.lifetime_slots);
        for slot in slots {
            lifetime::emit_end(self.context, &self.mcg.module, &self.mcg.builder, slot);
        }

        // The cleanup chain above can itself lower statements
        // (`defer return;` lowers as a recursive call back through
        // `lower_return → emit_function_exit`), and that recursion
        // may have already terminated the block. Re-check now that
        // every sub-emission is settled — the entry guard alone
        // can't catch this because the block became terminated
        // mid-`flush_pending_defers`.
        if self.current_block_is_terminated() {
            return Ok(());
        }
        // Source-side widening (`return EXPR;` against an `i64` slot
        // when EXPR is `i32`) is handled by sema's
        // `transforms::return_widening`, so `Some(v)` / `TailExpr`
        // reach here with the correct LLVM width and need no
        // coercion. The only zero-substitution left is `return;`
        // against a non-Unit effective slot — `void main` promoted
        // to `i32 main` falls off here.
        // Both valued shapes terminate identically; the split exists
        // so call sites read which source form produced the exit.
        let value = match reason {
            ExitReason::Return { value } => value,
            ExitReason::TailExpr { value } => Some(value),
        };
        let valued = match value {
            Some(v) => {
                // A coroutine resume function returns through the
                // uniform i64 machine ABI: widen the logical `T`
                // value with the same conventions the spawn thunk
                // uses (the pump narrows on the await side). Sema
                // stamped the machine on `async_frame`.
                Some(match self.async_resume_logical_ty() {
                    Some(ty) => widen_value_to_i64(self, Some(v), &ty)?.into(),
                    None => self.wrap_enum_return(v)?,
                })
            }
            None => self.zero_for_promoted_return()?,
        };
        match valued {
            Some(v) => self.emit_valued_terminator(v)?,
            None => {
                self.mcg.builder.build_return(None)?;
            }
        }
        Ok(())
    }

    /// Emit `ret v` for ordinary functions; `call __axle_exit(v); unreachable`
    /// for `main()`. The C-runtime exit sequence runs static destructors that
    /// block indefinitely on Windows (parking_lot cleanup racing OS thread
    /// teardown). `__axle_exit` calls `std::process::exit` → `ExitProcess`
    /// directly, bypassing it.
    fn emit_valued_terminator(&mut self, v: BasicValueEnum<'ctx>) -> Result<(), CodegenError> {
        if self.current_fn_is_main() {
            // `__axle_exit(i32)`: sema types main's effective return as i32,
            // so the value must already be an i32. Guard rather than trust
            // the caller — a width mismatch would otherwise surface only at
            // module-verify, not at this call site.
            let code = match v {
                BasicValueEnum::IntValue(iv) if iv.get_type().get_bit_width() == 32 => iv,
                _ => return Err(internal_err(msg::EXIT_CODE_NOT_I32)),
            };
            let i32_ty = self.context.i32_type();
            let exit_fn_ty = self.context.void_type().fn_type(&[i32_ty.into()], false);
            let exit_fn = self.declare_runtime_fn(symbol::EXIT, exit_fn_ty)?;
            self.mcg.builder.build_call(exit_fn, &[code.into()], "")?;
            self.mcg.builder.build_unreachable()?;
        } else {
            self.mcg.builder.build_return(Some(&v))?;
        }
        Ok(())
    }

    /// `true` when the current function is the program entry point
    /// (`main`). Used to choose `__axle_exit` over `ret i32` so the
    /// C-runtime exit sequence never runs (see inline comment above).
    fn current_fn_is_main(&self) -> bool {
        self.state
            .bindings
            .current_fn_id
            .and_then(|fid| self.hir.functions.get(fid.0 as usize))
            .map(|f| f.name == fn_name::MAIN)
            .unwrap_or(false)
    }

    /// Lift a bare enum tag into the `%T.Enum` wrapper struct when the
    /// current function returns an enum. The return path is the one
    /// site that doesn't already normalise — params wrap, loads / ctors
    /// produce the struct — so `return Enum::Variant;` would otherwise
    /// emit a bare `i32` against the `{ i32 }` return slot. Delegates to
    /// the shared `coerce_enum_boundary` (idempotent: a struct value
    /// passes through unchanged, a non-enum return type is a no-op) so
    /// the enum-boundary decision lives in one place.
    fn wrap_enum_return(
        &self,
        v: BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let Some(fid) = self.state.bindings.current_fn_id else {
            return Ok(v);
        };
        let Some(f) = self.hir.functions.get(fid.0 as usize) else {
            return Ok(v);
        };
        let ret_ty = f.return_type.clone();
        let v = super::aggregates::coerce_enum_boundary(self, &ret_ty, v)?;
        // A `T | null` value-primitive return widens a non-null `T`
        // (or the `null` literal) into the tagged `{ i1, T }` struct the
        // signature declares — `HashMap.get : V | null` returns either.
        super::nullable::coerce_nullable_boundary(self, &ret_ty, v)
    }

    /// `Some(return_type)` when the current function is an async
    /// resume machine (`async_frame` stamped by sema) — its valued
    /// returns widen to the i64 machine ABI.
    fn async_resume_logical_ty(&self) -> Option<HirType> {
        let fid = self.state.bindings.current_fn_id?;
        let f = self.hir.functions.get(fid.0 as usize)?;
        f.async_frame.map(|_| f.return_type.clone())
    }

    /// The canonical zero of the current function's effective return
    /// type when source-level `return;` (no value) meets a non-Unit
    /// LLVM return slot — `void main` promoted to `i32 main` is the
    /// only shape that lands here in production code. Returns `None`
    /// for true Unit-returning functions (which terminate as
    /// `ret void`) and for missing / out-of-range `current_fn_id`
    /// (fuzz / test fixture edge cases).
    fn zero_for_promoted_return(&mut self) -> Result<Option<BasicValueEnum<'ctx>>, CodegenError> {
        let Some(fid) = self.state.bindings.current_fn_id else {
            return Ok(None);
        };
        let Some(f) = self.hir.functions.get(fid.0 as usize) else {
            return Ok(None);
        };
        if matches!(f.effective_return_type, HirType::Unit) {
            return Ok(None);
        }
        let ty = self.mcg.type_mapper.map(&f.effective_return_type)?;
        Ok(Some(self.zero_of(ty)))
    }
}
