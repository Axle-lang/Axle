//! Post-call exception polling — `axle_has_exception()` check
//! inserted after every user-function call by `lower_llvm_call`.

use super::unwind::emit_unwind_propagation;
use crate::error::CodegenError;
use crate::hir_codegen::optimization::branch_weights::{self, BranchProfile};
use crate::hir_codegen::runtime_call::{RuntimeCall, RuntimeReturn};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{expect_int, expect_ptr};
use axle_common::abi::symbol;
use axle_hir::HirNodeId;

/// Emit the post-call exception-polling check. Inserted by
/// `lower_llvm_call` after every user-function call — checks
/// `axle_has_exception()`; on hit, either routes into the current
/// try-scope's dispatch BB (loading ptr + class_id from the runtime
/// thread-locals) or runs the propagation chain (cleanups + return
/// undef OR `axle_unhandled_exception` for `main`).
///
/// The hot path (no exception) is a single load + zero-branch. LLVM
/// could coalesce that load across consecutive call sites only if
/// `axle_has_exception` carried the read-only memory effect
/// (`memory(read)`), which promises the call mutates no state the
/// caller can observe. inkwell 0.9 exposes no API to set that
/// memory-effect attribute, so it is absent and each poll re-loads the
/// flag. The function does carry `nounwind` (via
/// `runtime_attrs::apply_runtime_purity_attrs`), which lets LLVM elide
/// unwind tables around the poll.
pub(in crate::hir_codegen) fn emit_post_call_unwind_check(
    cg: &mut ProgramCodegen,
    call_id: Option<HirNodeId>,
) -> Result<(), CodegenError> {
    let function = cg.current_function()?;
    let bool_ty = cg.context.bool_type();

    // Skip the check when the current block is already terminated —
    // the call we just emitted may have been a tail-call wrapped in
    // its own terminator, in which case appending more IR here
    // would emit dead code.
    if cg.current_block_is_terminated() {
        return Ok(());
    }

    // The runtime `axle_has_exception` returns a Rust `extern "C"`
    // `bool`, which is ABI-equivalent to an `i8` carrying a canonical
    // `0`/`1`. We read it as `i1`: that is sound *because* the runtime
    // guarantees the canonical low bit (`Option::is_some()`), so the
    // truncation to i1 always observes the right value. Any future
    // widening of the runtime return (`-> u8` / `-> i32`) MUST update
    // this declaration in lock-step, or the i1 read would silently pick
    // the wrong bit.
    let has_exc = expect_int(
        RuntimeCall::new(
            cg,
            symbol::HAS_EXCEPTION,
            RuntimeReturn::Basic(bool_ty.into()),
        )
        .build_basic(labels::LL_HAS_EXCEPTION_CALL)?,
        "axle_has_exception returns a bool (i1)",
    )?;

    let unwind_bb = cg.ir().append_in(function, labels::LL_POST_CALL_UNWIND);
    let normal_bb = cg.ir().append_in(function, labels::LL_POST_CALL_CONT);
    let branch_inst = cg.ir().cond_br(has_exc, unwind_bb, normal_bb)?;
    // Tag the unwind path as cold (1 / 2000) so LLVM's CFG layout
    // pushes the propagation block out of the hot path. Critical
    // for the polling model — without the hint, the branch
    // predictor + block reordering treat the two edges as equally
    // likely.
    branch_weights::attach(cg.context, branch_inst, BranchProfile::ExceptionUnwind)?;

    // Unwind path.
    cg.ir().position(unwind_bb);
    // Take the exception into SSA *first* on BOTH branches — read
    // class_id (non-clearing) then `take_exception` (clears both
    // slots) — so the runtime thread-local is clear before any
    // `finally` body runs. Otherwise a call inside `finally` would
    // re-observe this still-pending exception via its own post-call
    // poll and spuriously unwind (skipping the enclosing finallies and
    // re-arming an already-in-flight exception).
    let (ptr_val, class_val) = take_exception_into_ssa(cg)?;
    if let Some(scope) = cg.state.scopes.try_catch_stack.last().copied() {
        // Run the `finally` of any construct abandoned between this
        // call and the target try-scope (a call in a catch body whose
        // own try-scope was already popped). No-op for a call in the
        // try body — that finally runs via the dispatch/rethrow blocks.
        cg.emit_finallies_above_depth(scope.finally_depth)?;
        if !cg.current_block_is_terminated() {
            // Emit cleanups registered *inside* the try body (above
            // the try's snapshot depth) so a polled exception bubbling
            // up doesn't leak a `synchronized` lock pushed inside it,
            // then route into the dispatch chain — same shape as a
            // direct in-scope throw via `TryScope::store_and_branch`.
            cg.emit_cleanups_above_depth(scope.cleanup_depth)?;
            scope.store_and_branch(cg, ptr_val, class_val)?;
        }
    } else {
        // No enclosing try-scope: run every active `finally` (now with
        // the thread-local cleared), release the owned locals live at
        // this call site, re-arm the exception, then propagate
        // frame-by-frame (or abort in `main`).
        cg.emit_finallies_above_depth(0)?;
        if !cg.current_block_is_terminated() {
            // Re-run the owned-local scope-exit cleanups sema stamped for
            // this call. The normal-exit edge runs them as HIR statements,
            // but this synthesized unwind edge bypasses the statement
            // list — without re-running them every owned local in the
            // frame leaks. Sound against double-free:
            // this edge propagates OUT of the frame, so the normal-path
            // decs for these locals are never reached, and the cleanups
            // below (defers / synchronized / ffi-strings / arena) cover a
            // disjoint set.
            emit_call_site_unwind_cleanups(cg, call_id)?;
        }
        if !cg.current_block_is_terminated() {
            // Re-stash the exception into the runtime thread-local
            // (cleared above so the finallies ran clean) right before
            // the propagation terminator hands control back to the
            // caller's poll.
            emit_unwind_propagation(cg, ptr_val, class_val)?;
        }
    }

    // Continue normal control flow.
    cg.ir().position(normal_bb);
    Ok(())
}

/// Take the pending exception out of the runtime thread-local into SSA
/// values: read `CURRENT_EXCEPTION_CLASS_ID` (non-clearing) then
/// `TAKE_EXCEPTION` (clears both runtime slots). After this call the
/// thread-local is empty, so any `finally` body lowered next cannot
/// re-observe the in-flight exception through its own post-call poll.
/// The returned `(ptr, class_id)` carry the exception for the dispatch
/// chain or a re-stash before frame-by-frame propagation.
fn take_exception_into_ssa<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
) -> Result<
    (
        inkwell::values::PointerValue<'ctx>,
        inkwell::values::IntValue<'ctx>,
    ),
    CodegenError,
> {
    let i32_ty = cg.context.i32_type();
    let ptr_ty = cg.opaque_ptr_type();
    let class_val = expect_int(
        RuntimeCall::new(
            cg,
            symbol::CURRENT_EXCEPTION_CLASS_ID,
            RuntimeReturn::Basic(i32_ty.into()),
        )
        .build_basic(labels::LL_CLASS_ID_LOAD_CALL)?,
        "current exception class id is an i32",
    )?;
    let ptr_val = expect_ptr(
        RuntimeCall::new(
            cg,
            symbol::TAKE_EXCEPTION,
            RuntimeReturn::Basic(ptr_ty.into()),
        )
        .build_basic(labels::LL_TAKE_EXCEPTION_CALL)?,
        "take_exception returns the exception pointer",
    )?;
    Ok((ptr_val, class_val))
}

/// Re-emit the owned-local scope-exit cleanups sema stamped for the
/// throwing call `call_id`, in LIFO drop order, on the post-call unwind
/// edge. A `None` id or an unstamped call (nothing owned at that point)
/// is a no-op.
fn emit_call_site_unwind_cleanups(
    cg: &mut ProgramCodegen,
    call_id: Option<HirNodeId>,
) -> Result<(), CodegenError> {
    let Some(id) = call_id else {
        return Ok(());
    };
    // Clone the stamped list out of the borrowed HIR so each statement can
    // lower through `&mut cg` without aliasing the program reference.
    let Some(stmts) = cg.hir.call_site_unwind_cleanups.get(&id).cloned() else {
        return Ok(());
    };
    for stmt in &stmts {
        crate::hir_codegen::stmt::dispatcher::lower(cg, stmt)?;
        if cg.current_block_is_terminated() {
            break;
        }
    }
    Ok(())
}
