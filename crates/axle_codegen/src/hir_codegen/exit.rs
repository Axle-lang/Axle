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
//! makes step 2 impossible to forget. Before this consolidation, the
//! tail-expression path in [`super::functions::emit_body`] skipped
//! `emit_pending_cleanups`. The bug is unreachable today
//! (`Synchronized` is always a stmt, never an expr) but the fragile
//! branching invited a regression as soon as a future construct could
//! push a cleanup frame in expression position.
//!
//! `Throw` is **not** routed through here. The unwind chain
//! ([`super::ctx::cleanup::unwind_chain::run`]) now uses the same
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

use super::optimization::lifetime;
use super::ProgramCodegen;
use crate::error::CodegenError;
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
        // Canonical clean-exit chain — defers first (they may read
        // bindings the cleanup chain is about to invalidate), then
        // synchronized unlocks, then the per-function arena reset.
        self.flush_pending_defers()?;
        self.emit_pending_cleanups()?;
        self.emit_owned_ffi_string_frees()?;
        super::functions::emit_arena_reset_if_used(self)?;

        // Close every alloca lifetime registered during body emission.
        // `mem::take` empties the vec so the
        // [`super::ctx::ScopeStacks::assert_clean`] post-condition holds
        // — a leftover slot would surface here as an "lifetime_slots
        // leaked across functions" panic in the next `EmitFnCtx::new`.
        let slots = std::mem::take(&mut self.state.scopes.lifetime_slots);
        for slot in slots {
            lifetime::emit_end(self.context, &self.mcg.module, &self.mcg.builder, slot);
        }

        match reason {
            ExitReason::Return { value: Some(v) } => {
                self.mcg.builder.build_return(Some(&v))?;
            }
            ExitReason::Return { value: None } => {
                self.mcg.builder.build_return(None)?;
            }
            ExitReason::TailExpr { value } => {
                self.mcg.builder.build_return(Some(&value))?;
            }
        }
        Ok(())
    }
}
