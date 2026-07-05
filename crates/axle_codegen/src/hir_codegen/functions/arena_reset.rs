//! Arena reset emission.
//!
//! The "does this function use the arena?" decision is precomputed
//! by sema's [`axle_sema::hir_analyses::arena_usage`] pass
//! and stored on [`axle_hir::HirFunction::uses_arena`]. Every exit
//! path in codegen (return / throw / unwind) calls this helper,
//! which reads the field on the function currently being lowered
//! and emits the reset only when it's set.

use crate::error::CodegenError;
use crate::hir_codegen::alloc::arena_inline::arena_globals_if_present;
use crate::hir_codegen::runtime::call_builder::{RuntimeCall, RuntimeReturn};
use crate::hir_codegen::ProgramCodegen;
use crate::labels::LL_ARENA_RESET_CALL;

/// Emit a single `call void @axle_arena_reset(...)` if the function
/// being lowered touches the arena at all. No-op when sema's
/// `analysis::arena_usage` recorded `false`, so functions without
/// arena allocations pay nothing.
///
/// Called immediately before each `build_return` (explicit return,
/// implicit tail return, default return) and the runtime-throw
/// abort path. Must run AFTER any pending defer block — defers may
/// still need the arena values.
///
/// ## Atomic FFI
///
/// The reset is atomic at the FFI boundary: codegen passes the
/// addresses of the three thread-local globals
/// (`@axle_arena_cursor : i64` / `@axle_arena_chunk_base : ptr` /
/// `@axle_arena_chunk_end : i64`, matching `ArenaGlobals`) so the
/// runtime recycles chunks AND
/// zeroes the cursor/base/end in one call. Folding the reset and
/// the cursor/base/end zeroing into one runtime call leaves no
/// window where a caller of `axle_arena_reset` could observe a
/// stale cursor and produce a use-after-free on the next
/// allocation.
///
/// When no `ArenaAlloc` was emitted in this module the lazy
/// globals haven't been created; we pass null and the runtime
/// skips the writes.
pub(in crate::hir_codegen) fn emit_arena_reset_if_used(
    cg: &mut ProgramCodegen,
) -> Result<(), CodegenError> {
    if !cg.state.bindings.current_fn_uses_arena {
        return Ok(());
    }
    let null = cg.opaque_ptr_type().const_null();
    let (cursor_ptr, base_ptr, end_ptr) =
        arena_globals_if_present(cg).map_or((null, null, null), |g| {
            (
                g.cursor.as_pointer_value(),
                g.chunk_base.as_pointer_value(),
                g.chunk_end.as_pointer_value(),
            )
        });
    RuntimeCall::new(
        cg,
        axle_common::abi::symbol::ARENA_RESET,
        RuntimeReturn::Void,
    )
    .arg_ptr(cursor_ptr)
    .arg_ptr(base_ptr)
    .arg_ptr(end_ptr)
    .build(LL_ARENA_RESET_CALL)?;
    Ok(())
}
