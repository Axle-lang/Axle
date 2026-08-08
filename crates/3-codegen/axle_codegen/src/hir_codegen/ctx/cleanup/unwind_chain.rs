//! Single-source-of-truth unwind cleanup chain.
//!
//! The one place the throw-path cleanup sequence
//! ```ignore
//! cg.flush_pending_defers()?;
//! cg.emit_pending_cleanups()?;
//! cg.emit_owned_ffi_string_frees()?;
//! cg.emit_arena_rewind_if_used()?;
//! ```
//! is expressed, shared by `exceptions::lower_throw`,
//! `exceptions::unwind::emit_unwind_propagation`, and
//! `exceptions::unwind::rethrow_exception` so a new step lands in
//! exactly one spot.
//!
//! Ordering matches the clean-exit chain in
//! [`crate::hir_codegen::exit`]: **defers first**, then
//! `synchronized` unlocks, then owned-FFI-string frees, then the
//! per-function arena rewind. Both chains agree, so a
//! `synchronized (m) { defer X; throw }` observes the same sequence
//! on the throw path as a `return` taken from the same body — `X`
//! runs before the mutex unlock in both directions.

use crate::error::CodegenError;
use crate::hir_codegen::ctx::ProgramCodegen;

/// Run the standard unwind cleanup chain: pending `defer` blocks,
/// `synchronized` unlocks, owned-FFI-string frees, then the
/// per-function arena rewind. The
/// caller is responsible for emitting the matching terminator
/// (typically `emit_unwind_terminator` or
/// `emit_runtime_throw`-then-terminator) after this returns.
pub(in crate::hir_codegen) fn run(cg: &mut ProgramCodegen) -> Result<(), CodegenError> {
    cg.flush_pending_defers()?;
    cg.emit_pending_cleanups()?;
    cg.emit_owned_ffi_string_frees()?;
    cg.emit_arena_rewind_if_used()?;
    Ok(())
}

/// `true` when [`run`] would emit no instruction at all — one condition per
/// step, in the same order, each the emptiness test that step already makes
/// for itself before emitting anything.
///
/// Lives beside `run` for the reason `run` itself exists: a fifth step must
/// land in both, or a caller that skipped the chain on the strength of this
/// predicate would silently skip that step too. It exists so the post-call
/// unwind edge can tell "this edge runs cleanup code" from "this edge is a
/// bare terminator" *before* emitting anything into it.
pub(in crate::hir_codegen) fn is_empty(cg: &ProgramCodegen) -> bool {
    cg.current_defer_depth() == 0
        && cg.current_cleanup_depth() == 0
        && cg.state.scopes.owned_ffi_strings.is_empty()
        && cg.state.bindings.current_fn_arena_mark.is_none()
}
