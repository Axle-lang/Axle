//! Arena reset emission.
//!
//! The "does this function use the arena?" decision is precomputed
//! by sema's [`axle_sema::hir_builder::analysis::arena_usage`] pass
//! and stored on [`axle_hir::HirFunction::uses_arena`]. Every exit
//! path in codegen (return / throw / unwind) calls this helper,
//! which reads the field on the function currently being lowered
//! and emits `axle_arena_reset()` only when it's set.

use super::super::ProgramCodegen;
use crate::error::CodegenError;

/// Emit a single `call void @axle_arena_reset()` if the function
/// being lowered touches the arena at all. No-op when sema's
/// `analysis::arena_usage` recorded `false`, so functions without
/// arena allocations pay nothing.
///
/// Called immediately before each `build_return` (explicit return,
/// implicit tail return, default return) and the runtime-throw
/// abort path. Must run AFTER any pending defer block — defers may
/// still need the arena values.
pub(in crate::hir_codegen) fn emit_arena_reset_if_used<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<(), CodegenError> {
    if !cg.state.bindings.current_fn_uses_arena {
        return Ok(());
    }
    use super::super::runtime_call::{RuntimeCall, RuntimeReturn};
    use crate::labels::LL_ARENA_RESET_CALL;
    RuntimeCall::new(
        cg,
        axle_common::abi::symbol::ARENA_RESET,
        RuntimeReturn::Void,
    )
    .build(LL_ARENA_RESET_CALL)?;
    Ok(())
}
