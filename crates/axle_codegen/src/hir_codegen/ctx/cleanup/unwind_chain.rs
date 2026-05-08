//! Single-source-of-truth unwind cleanup chain.
//!
//! Replaces the three hand-rolled
//! ```ignore
//! cg.emit_pending_cleanups()?;
//! cg.flush_pending_defers()?;
//! super::super::functions::emit_arena_reset_if_used(cg)?;
//! ```
//! sequences in `exceptions::throw_stmt`,
//! `exceptions::unwind::emit_unwind_propagation`, and
//! `exceptions::unwind::rethrow_exception`. A future fourth step
//! (the audit notes "release arena_refs locaux" as a candidate) now
//! lands in exactly one place.
//!
//! NOTE on ordering: this helper preserves the **cleanups-first**
//! order that all three unwind sites used. The clean-exit chain in
//! [`super::super::super::exit`] runs **defers-first** instead. The
//! mismatch is documented as a follow-up; consolidating on a single
//! order would change observable behaviour and is out of scope for
//! the cleanup-only Phase C of the codegen audit.

use super::super::ProgramCodegen;
use crate::error::CodegenError;

/// Run the standard unwind cleanup chain: `synchronized` unlocks,
/// pending `defer` blocks, then the per-function arena reset. The
/// caller is responsible for emitting the matching terminator
/// (typically `emit_unwind_terminator` or
/// `emit_runtime_throw`-then-terminator) after this returns.
pub(crate) fn run<'ctx, 'hir>(cg: &mut ProgramCodegen<'ctx, 'hir>) -> Result<(), CodegenError> {
    cg.emit_pending_cleanups()?;
    cg.flush_pending_defers()?;
    crate::hir_codegen::functions::emit_arena_reset_if_used(cg)?;
    Ok(())
}
