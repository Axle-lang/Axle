//! Single-source-of-truth unwind cleanup chain.
//!
//! The one place the throw-path cleanup sequence
//! ```ignore
//! cg.flush_pending_defers()?;
//! cg.emit_pending_cleanups()?;
//! cg.emit_owned_ffi_string_frees()?;
//! crate::hir_codegen::functions::emit_arena_reset_if_used(cg)?;
//! ```
//! is expressed, shared by `exceptions::lower_throw`,
//! `exceptions::unwind::emit_unwind_propagation`, and
//! `exceptions::unwind::rethrow_exception` so a new step lands in
//! exactly one spot.
//!
//! Ordering matches the clean-exit chain in
//! [`crate::hir_codegen::exit`]: **defers first**, then
//! `synchronized` unlocks, then owned-FFI-string frees, then the
//! per-function arena reset. Both chains agree, so a
//! `synchronized (m) { defer X; throw }` observes the same sequence
//! on the throw path as a `return` taken from the same body — `X`
//! runs before the mutex unlock in both directions.

use crate::error::CodegenError;
use crate::hir_codegen::ctx::ProgramCodegen;

/// Run the standard unwind cleanup chain: pending `defer` blocks,
/// `synchronized` unlocks, owned-FFI-string frees, then the
/// per-function arena reset. The
/// caller is responsible for emitting the matching terminator
/// (typically `emit_unwind_terminator` or
/// `emit_runtime_throw`-then-terminator) after this returns.
pub(in crate::hir_codegen) fn run(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    cg.flush_pending_defers()?;
    cg.emit_pending_cleanups()?;
    cg.emit_owned_ffi_string_frees()?;
    crate::hir_codegen::functions::emit_arena_reset_if_used(cg)?;
    Ok(())
}
