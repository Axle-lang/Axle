//! One iteration's body, and the arena scope it runs under.
//!
//! Entry: the body block appended but not positioned on, and the loop's
//! stamped payload. Exit: the body lowered, the loop context popped, and the
//! iteration's arena and owned-FFI-string reclamation emitted on the
//! fall-through edge — but **no** terminator: whether the tail carries the
//! induction step or branches to a dedicated update block is
//! [`super::lower`]'s to decide.

use axle_codegen_kernel::ir::Block;

use super::plan::RangeLoopPlan;
use crate::error::CodegenError;
use crate::hir_codegen::alloc::{arena_finalizer, arena_inline};
use crate::hir_codegen::dispatch_stmt::lower_block;
use crate::hir_codegen::ProgramCodegen;

/// The three basic blocks [`emit_range_body`] wires the body between.
///
/// `continue_target` is whichever block runs the increment for this iteration,
/// so a `continue` statement inside the body jumps there.
pub(super) struct RangeBodySites<'ctx> {
    pub(super) body_bb: Block<'ctx>,
    pub(super) continue_target: Block<'ctx>,
    pub(super) exit_bb: Block<'ctx>,
}

/// Push the loop context (so `break` / `continue` land on the right blocks)
/// and lower the body between the arena mark and its rewind.
pub(super) fn emit_range_body<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    sites: RangeBodySites<'ctx>,
    plan: &RangeLoopPlan<'_>,
) -> Result<(), CodegenError> {
    cg.ir().position(sites.body_bb);
    // Snapshot the bump position at the top of the iteration so the
    // rewind below reclaims exactly this iteration's allocations. Sema's
    // `loop_arena_scope` only stamps the flag once it has proved no arena
    // value outlives the iteration.
    let arena_mark = if plan.arena_per_iteration {
        Some(arena_inline::emit_arena_mark(cg)?)
    } else {
        None
    };
    // Captured beside the bump position, and gated apart from it: the two
    // calls land in the hot loop, and a body of plain data — what the
    // per-iteration arena exists for — must keep paying nothing.
    let arena_finalizer_mark = if plan.arena_finalizers_per_iteration {
        Some(arena_finalizer::emit_mark(cg)?)
    } else {
        None
    };
    // Both marks ride the loop context so `break` / `continue` run and rewind
    // on their own edges too (`stmt::break_continue`).
    let ffi_string_depth = cg.push_loop_context(
        sites.continue_target,
        sites.exit_bb,
        arena_mark,
        arena_finalizer_mark,
    );
    lower_block(cg, plan.body)?;
    // Free this iteration's owned FFI strings before the back-edge, as
    // break / continue do — else the slot is overwritten next iteration
    // without a free. Only non-escaping strings register here
    // (`ffi_string_ownership` drops the flag for one handed to a retaining
    // method); the freed slot is nulled, so the exit sweep never re-frees.
    //
    // A self-terminated body (every path returns / throws / breaks) needs
    // neither: those edges carry their own rewind.
    if !cg.current_block_is_terminated() {
        cg.emit_owned_ffi_string_frees_above_depth(ffi_string_depth)?;
        // Before the increment and the back-edge, mirroring
        // `HirLoopBuilder::build`. The increment helpers run after this
        // and close the fall-through.
        // Registered teardowns first: their objects live in the chunks the
        // rewind is about to hand back, and the next iteration bumps into
        // those same chunks.
        if let Some(at) = arena_finalizer_mark {
            arena_finalizer::emit_run_to(cg, at)?;
        }
        if let Some(mark) = arena_mark {
            arena_inline::emit_arena_reset_to_mark(cg, mark)?;
        }
    }
    cg.state.scopes.loop_stack.pop();
    Ok(())
}
