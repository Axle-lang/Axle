//! Post-call exception polling — `axle_has_exception()` check
//! inserted after every user-function call by `lower_llvm_call`.

use axle_common::abi::symbol;
use axle_hir::HirStmt;

use axle_codegen_kernel::bounds::{GuardSplit, SplitLabels};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Cond, Int, Pointer};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::cleanup::unwind_chain;
use crate::hir_codegen::ctx::TryScope;
use crate::hir_codegen::exceptions::unwind::{emit_unwind_propagation, emit_unwind_terminator};
use crate::hir_codegen::optimization::branch_weights::{self, BranchProfile};
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::hir_codegen::stmt::dispatcher;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Emit the post-call exception-polling check. Inserted by
/// `lower_llvm_call` after every user-function call — checks
/// `axle_has_exception()`; on hit, either routes into the current
/// try-scope's dispatch BB (loading ptr + class_id from the runtime
/// thread-locals) or runs the propagation chain (cleanups + return
/// undef OR `axle_unhandled_exception` for `main`).
///
/// `unwind_cleanups` are the owned-local releases this edge must replay,
/// supplied by the caller from wherever the site carries them.
///
/// The hot path (no exception) is a single load + zero-branch.
/// `axle_has_exception` carries `memory(read)`, `nounwind`, `nofree`,
/// `nosync` and `willreturn` from its `runtime_attrs::CATALOG` row, so LLVM
/// may coalesce the load across consecutive polls and needs no unwind tables
/// around them.
///
/// The unwind arm is emitted only when something has to run on it; see
/// [`is_bare_unwind_edge`].
pub(in crate::hir_codegen) fn emit_post_call_unwind_check(
    cg: &mut ProgramCodegen,
    unwind_cleanups: &[HirStmt],
) -> Result<(), CodegenError> {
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
    let has_exc = Cond::assume(downcast::expect_int(
        RuntimeCall::new(cg, symbol::HAS_EXCEPTION).build_basic(labels::LL_HAS_EXCEPTION_CALL)?,
        "axle_has_exception returns a bool (i1)",
    )?);

    // The guard skeleton is the kernel's: two blocks, the branch, and the
    // builder left inside the cold one. What stays here is the body that arm
    // runs, which is anything but one call.
    let split = cg
        .ir()
        .guard_split(
            has_exc,
            &SplitLabels {
                abort_block: labels::LL_POST_CALL_UNWIND,
                ok_block: labels::LL_POST_CALL_CONT,
            },
        )?
        .ok_or_else(|| internal_err(msg::POST_CALL_GUARD_FOLDED))?;
    // Nothing runs on this edge before the terminator: no try-scope to
    // dispatch into, no `finally` body, no call-site cleanup, and an empty
    // unwind chain. Taking the exception out of the runtime thread-local
    // only to hand it straight back via `__axle_throw` would be a
    // round-trip — three opaque runtime calls that restore the state they
    // found. Leave it armed and terminate: `main` aborts on it,
    // any other frame returns undef and the caller's own poll observes the
    // very slot this frame would have rewritten.
    if is_bare_unwind_edge(cg, unwind_cleanups) {
        emit_unwind_terminator(cg)?;
        return weight_unwind_edge(cg, split);
    }
    // Take the exception into SSA *first* on BOTH branches — read
    // class_id (non-clearing) then `take_exception` (clears both
    // slots) — so the runtime thread-local is clear before any
    // `finally` body runs. Otherwise a call inside `finally` would
    // re-observe this still-pending exception via its own post-call
    // poll and spuriously unwind (skipping the enclosing finallies and
    // re-arming an already-in-flight exception).
    let (ptr_val, class_val) = take_exception_into_ssa(cg)?;
    match cg.state.scopes.try_catch_stack.last().copied() {
        Some(scope) => route_into_try_scope(cg, scope, unwind_cleanups, ptr_val, class_val)?,
        None => propagate_out_of_frame(cg, unwind_cleanups, ptr_val, class_val)?,
    }

    weight_unwind_edge(cg, split)
}

/// Resume on the hot path and weight the branch the guard emitted.
///
/// The cold edge is tagged so LLVM's CFG layout pushes the propagation block
/// off the hot path — critical for the polling model, since without the hint
/// the branch predictor and block reordering treat the two edges as equally
/// likely. The branch is the guard's receipt: it is handed back only by the
/// resume, which is what stops a caller weighting an edge it never left.
fn weight_unwind_edge(
    cg: &mut ProgramCodegen<'_, '_>,
    split: GuardSplit<'_>,
) -> Result<(), CodegenError> {
    let branch = cg.ir().resume_after_guard(split);
    branch_weights::attach(cg.md(), branch, BranchProfile::ExceptionUnwind)
}

/// Hand the exception to the enclosing `try`'s dispatch chain — the same shape
/// a direct in-scope `throw` takes through `TryScope::store_and_branch`.
///
/// `unwind_cleanups` are the owned locals the `try` body declared and still
/// holds at this site. Sema bounded them at the body's first scope, so the
/// catch keeps everything declared before the `try`.
fn route_into_try_scope<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    scope: TryScope<'ctx>,
    unwind_cleanups: &[HirStmt],
    ptr_val: Pointer<'ctx>,
    class_val: Int<'ctx>,
) -> Result<(), CodegenError> {
    // The `finally` of any construct abandoned between this call and the
    // target scope — a call in a catch body whose own try-scope was already
    // popped. A call in the try body is a no-op here: that finally runs
    // through the dispatch / rethrow blocks instead.
    cg.emit_finallies_above_depth(scope.finally_depth)?;
    if cg.current_block_is_terminated() {
        return Ok(());
    }
    emit_call_site_unwind_cleanups(cg, unwind_cleanups)?;
    if cg.current_block_is_terminated() {
        return Ok(());
    }

    // Cleanups registered *inside* the try body — above the try's snapshot
    // depth — so a polled exception bubbling up does not leak a
    // `synchronized` lock pushed within it.
    cg.emit_cleanups_above_depth(scope.cleanup_depth)?;
    scope.store_and_branch(cg, ptr_val, class_val)
}

/// No enclosing try-scope: run every active `finally` with the thread-local
/// already cleared, release the owned locals live at this call site, re-arm
/// the exception and hand it to the caller's own poll — or abort, in `main`.
fn propagate_out_of_frame<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    unwind_cleanups: &[HirStmt],
    ptr_val: Pointer<'ctx>,
    class_val: Int<'ctx>,
) -> Result<(), CodegenError> {
    cg.emit_finallies_above_depth(0)?;

    if !cg.current_block_is_terminated() {
        // Re-run the owned-local scope-exit cleanups sema stamped for this
        // call. The normal-exit edge runs them as HIR statements, and this
        // synthesised unwind edge bypasses the statement list — without
        // re-running them every owned local in the frame leaks. Sound against
        // a double free: this edge propagates OUT of the frame, so the
        // normal-path decrements for these locals are never reached, and the
        // unwind chain's own cleanups (synchronized / ffi-strings / arena)
        // cover a disjoint set.
        emit_call_site_unwind_cleanups(cg, unwind_cleanups)?;
    }

    if !cg.current_block_is_terminated() {
        // Re-stash into the runtime thread-local — cleared above so the
        // finallies ran clean — right before the propagation terminator hands
        // control back to the caller's poll.
        emit_unwind_propagation(cg, ptr_val, class_val)?;
    }
    Ok(())
}

/// `true` when the post-call unwind edge carries no code at all between its
/// entry and its terminator, so the exception can stay where the callee left
/// it.
///
/// One conjunct per thing that edge can emit, in the order it emits them:
///
/// * a try-scope on the stack routes into its dispatch chain, which consumes
///   the `(value, class_id)` pair as SSA and so needs the take;
/// * an active `finally` body is arbitrary user code, and it must not
///   re-observe the in-flight exception through its own post-call poll —
///   that is the whole reason the take happens before it;
/// * a call-site unwind cleanup releases the owned locals live here;
/// * a non-empty [`unwind_chain`] runs `synchronized` unlocks,
///   owned-FFI-string frees or the arena rewind.
///
/// Any one of them makes the take load-bearing. All four absent, and the take
/// plus its matching `__axle_throw` cancel out.
fn is_bare_unwind_edge(cg: &ProgramCodegen, unwind_cleanups: &[HirStmt]) -> bool {
    cg.state.scopes.try_catch_stack.is_empty()
        && cg.current_finally_depth() == 0
        && unwind_cleanups.is_empty()
        && unwind_chain::is_empty(cg)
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
) -> Result<(Pointer<'ctx>, Int<'ctx>), CodegenError> {
    let class_val = downcast::expect_int(
        RuntimeCall::new(cg, symbol::CURRENT_EXCEPTION_CLASS_ID)
            .build_basic(labels::LL_CLASS_ID_LOAD_CALL)?,
        "CURRENT_EXCEPTION_CLASS_ID returns the class id as an integer",
    )?;
    let ptr_val = downcast::expect_ptr(
        RuntimeCall::new(cg, symbol::TAKE_EXCEPTION).build_basic(labels::LL_TAKE_EXCEPTION_CALL)?,
        "take_exception returns the exception pointer",
    )?;
    Ok((ptr_val, class_val))
}

/// Re-emit the owned-local scope-exit cleanups sema stamped for the
/// throwing site, in LIFO drop order, on the post-call unwind edge. An
/// empty list (nothing owned at that point) is a no-op.
fn emit_call_site_unwind_cleanups(
    cg: &mut ProgramCodegen,
    stmts: &[HirStmt],
) -> Result<(), CodegenError> {
    for stmt in stmts {
        dispatcher::lower(cg, stmt)?;
        if cg.current_block_is_terminated() {
            break;
        }
    }
    Ok(())
}
