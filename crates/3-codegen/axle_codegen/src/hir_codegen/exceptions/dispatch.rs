//! Try-body lowering, dispatch chain, catch-handler bodies, and the
//! rethrow tail when no catch matches.

use axle_common::abi::{symbol, EXCEPTION_CLASS_ID_KIND};
use axle_hir::{HirBlock, HirCatchClause};

use axle_codegen_kernel::compare::IntCmp;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Block, Cond, Function, Int, Value};

use super::finally::{BlockAfterFinally, RunnableFinally};
use super::try_layout::TryCatchLayout;
use super::unwind::rethrow_exception;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::{CaughtExceptionOwner, ExitRelease, PendingException, TryScope};
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::hir_codegen::slot::LocalSlot;
use crate::hir_codegen::{dispatch_stmt, read, ProgramCodegen};
use crate::labels;

/// Phase 2 — push the try-scope, lower the body, pop, and bridge
/// the no-exception fall-through to `exit_bb`. Throws inside the
/// body branch to `dispatch_bb` via the scope on the stack.
///
/// Returns the exit releases the sites routed into this scope registered, which
/// the rethrow tail needs once the exception has found no handler.
pub(super) fn emit_try_body_with_scope<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    layout: &TryCatchLayout<'ctx>,
    try_block: &HirBlock,
) -> Result<Vec<ExitRelease>, CodegenError> {
    let cleanup_depth = cg.current_cleanup_depth();
    let finally_depth = cg.current_finally_depth();
    // Snapshot the owner depth so a throw routed to this scope releases only the
    // handlers pushed inside its try body — an enclosing handler's object sits
    // at or below this floor and is left for its own exit.
    let caught_exception_depth = cg.state.scopes.caught_exception_owners.len();
    cg.state.scopes.open_try(TryScope {
        value_slot: layout.value_slot,
        class_slot: layout.class_slot,
        exit_release_slot: layout.exit_release_slot,
        dispatch_bb: layout.dispatch_bb,
        cleanup_depth,
        finally_depth,
        caught_exception_depth,
    });
    let body_result = dispatch_stmt::lower_block(cg, try_block);
    let releases = cg.state.scopes.close_try()?;
    body_result?;
    // Normal try-body completion routes through `finally_bb` (run the
    // finally, then branch to `exit_bb`) when a `finally` is present.
    cg.ir()
        .branch_to(layout.finally_bb.unwrap_or(layout.exit_bb))?;
    Ok(releases)
}

/// Phase 3 — emit the dispatch chain at `dispatch_bb`: the thrown class is
/// loaded once and compared against each catch clause in order, branching to the
/// matching handler or the next test.
///
/// A `try` that keeps its rethrow tail ends the chain there, and the builder
/// sits on that block for [`emit_rethrow_tail`]. One sema proved to rethrow
/// nothing has no such tail: whatever arrives is some clause's, so the last
/// clause is entered without a test.
pub(super) fn emit_dispatch_chain<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    function: Function<'ctx>,
    layout: &TryCatchLayout<'ctx>,
    catches: &[HirCatchClause],
) -> Result<(), CodegenError> {
    cg.ir().position(layout.dispatch_bb);
    match (layout.rethrow_bb, catches.split_last()) {
        (Some(rethrow_bb), _) => emit_clause_tests(cg, function, layout, catches, rethrow_bb),
        (None, Some((_, earlier))) => {
            let last = layout.handler_block(earlier.len())?;
            emit_clause_tests(cg, function, layout, earlier, last)
        }
        // Nothing can reach a `try` that has no clause and rethrows nothing.
        (None, None) => {
            cg.ir().unreachable()?;
            Ok(())
        }
    }
}

/// Test `clauses` in order against the thrown class, falling to `otherwise`
/// when none matches, and leave the builder on `otherwise`.
///
/// With no clause to test the dispatch entry goes straight to `otherwise`, and
/// the class is not loaded: the load exists only to be compared.
fn emit_clause_tests<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    function: Function<'ctx>,
    layout: &TryCatchLayout<'ctx>,
    clauses: &[HirCatchClause],
    otherwise: Block<'ctx>,
) -> Result<(), CodegenError> {
    if clauses.is_empty() {
        cg.ir().br(otherwise)?;
        cg.ir().position(otherwise);
        return Ok(());
    }
    let class_val = cg
        .ir()
        .load_int_at(layout.class_slot, labels::LL_TRY_CLASS_LOAD)?;
    for (i, clause) in clauses.iter().enumerate() {
        let ids = clause_class_ids(cg, clause)?;
        let next_bb = if i + 1 == clauses.len() {
            otherwise
        } else {
            cg.ir()
                .append_in(function, &labels::ll_try_dispatch_next(i))
        };
        let cond = match_any_id(cg, class_val, &ids, i)?;
        cg.ir().cond_br(cond, layout.handler_block(i)?, next_bb)?;
        cg.ir().position(next_bb);
    }
    Ok(())
}

/// Every class id a clause accepts: the union of each member's subclass id-set,
/// so a multi-catch `X | Y` matches a thrown class in ANY member's closure,
/// mirroring sema. A non-class type is an Internal error (sema rejects it
/// upstream) rather than an orphaned handler block.
fn clause_class_ids<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    clause: &HirCatchClause,
) -> Result<Vec<u32>, CodegenError> {
    let mut ids = Vec::new();
    for ty in &clause.exception_types {
        let Some(expected) = ty.peel_class_id() else {
            return Err(internal_err(msg::CATCH_NON_CLASS_TYPE.to_string()));
        };
        // The `TypeId` stays a `TypeId` all the way to the id set; only the LLVM
        // constants take the raw discriminant (CONV-016).
        ids.extend(read::class::catch_accepts(cg, expected).iter().map(|t| t.0));
    }
    Ok(ids)
}

/// Emit `class_val == ids[0] || class_val == ids[1] || …` as a chain
/// of `icmp eq` reduced with `or`. `ids` must be non-empty —
/// `HirProgram::catch_closure` guarantees this (it seeds with `expected`).
/// `dispatch_idx` is the enclosing catch's position; it's threaded
/// into the label namespace so a try with multiple catches doesn't
/// produce IR-name collisions across the chain.
fn match_any_id<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class_val: Int<'ctx>,
    ids: &[u32],
    dispatch_idx: usize,
) -> Result<Cond<'ctx>, CodegenError> {
    let mut acc: Option<Cond<'ctx>> = None;
    for (j, id) in ids.iter().enumerate() {
        let cmp = cg.ir().int_compare(
            IntCmp::Eq,
            class_val,
            cg.ir()
                .const_of_kind(EXCEPTION_CLASS_ID_KIND, i128::from(*id)),
            &labels::ll_try_dispatch_cmp_sub(dispatch_idx, j),
        )?;
        acc = Some(match acc {
            None => cmp,
            Some(prev) => {
                cg.ir()
                    .cond_or(prev, cmp, &labels::ll_try_dispatch_or(dispatch_idx, j))?
            }
        });
    }
    acc.ok_or_else(|| internal_err(msg::CATCH_CLOSURE_EMPTY.to_string()))
}

/// Phase 4a — the "no catch matched" tail. Positions on the rethrow
/// block, runs the `finally` body inline (the pending exception is
/// held in the slots, so it survives), then reloads the value + class
/// slots and propagates to an outer try-scope if present, else
/// `__axle_throw + unreachable`. A `finally` that terminates the block
/// (its own `return` / `throw`) supersedes the in-flight exception.
pub(super) fn emit_rethrow_tail<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    layout: &TryCatchLayout<'ctx>,
    finally: &RunnableFinally<'_>,
    releases: Vec<ExitRelease>,
) -> Result<(), CodegenError> {
    let Some(rethrow_bb) = layout.rethrow_bb else {
        return Ok(());
    };
    cg.ir().position(rethrow_bb);
    match finally.emit_inline(cg)? {
        // The `finally` returned or threw: it superseded the in-flight
        // exception, which is dropped with the sealed block.
        BlockAfterFinally::Terminated => Ok(()),
        BlockAfterFinally::Live => {
            // Read after the `finally`: this scope is already popped, so
            // nothing it ran routed into these slots.
            let exception = PendingException {
                object: cg
                    .ir()
                    .load_ptr_at(layout.value_slot, labels::LL_TRY_VALUE_LOAD)?,
                class_id: cg
                    .ir()
                    .load_int_at(layout.class_slot, labels::LL_TRY_CLASS_LOAD)?,
                exit_release: cg
                    .ir()
                    .load_int_at(layout.exit_release_slot, labels::LL_TRY_EXIT_RELEASE_LOAD)?,
            };
            rethrow_exception(cg, exception, releases)
        }
    }
}

/// Phase 4b — for each catch clause: bind its variable to the
/// loaded exception pointer, lower its body, then branch to
/// `exit_bb` unless the body already terminated.
pub(super) fn emit_catch_handlers<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    layout: &TryCatchLayout<'ctx>,
    catches: &[HirCatchClause],
) -> Result<(), CodegenError> {
    for (i, catch) in catches.iter().enumerate() {
        cg.ir().position(layout.handler_block(i)?);
        let bound = cg
            .ir()
            .load_at(layout.value_slot, labels::LL_TRY_VALUE_LOAD)?;
        bind_caught_exception(cg, catch, bound)?;
        let owner = CaughtExceptionOwner {
            frame_field: catch.frame_field,
            value_slot: layout.value_slot,
        };
        // Register the owned object for the exits that bypass the
        // normal-completion free below — `return`, `break`, `continue` — while
        // the handler body is lowered. Only a `binding_owned` handler owns it:
        // a binding that escapes is released nowhere (a leak, never a dangling
        // alias), and a `throw` of the binding is the escaping case, so the
        // throw edges never free it and the rethrow re-stashes it.
        if catch.binding_owned {
            cg.state.scopes.caught_exception_owners.push(owner);
        }
        let body_result = dispatch_stmt::lower_block(cg, &catch.body);
        if catch.binding_owned {
            cg.state.scopes.pop_caught_exception_owner()?;
        }
        body_result?;
        // Catch-binding drop glue: free when sema proved the caught pointer
        // does not escape and the block is still live. An abrupt exit already
        // released the object through the owner stack above, so freeing here
        // would be a second release.
        if catch.binding_owned && !cg.current_block_is_terminated() {
            emit_caught_exception_free(cg, owner)?;
        }
        // A catch that completes normally routes through `finally_bb`
        // (run the finally, then branch to `exit_bb`) when present.
        cg.ir()
            .branch_to(layout.finally_bb.unwrap_or(layout.exit_bb))?;
    }
    Ok(())
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Free every caught exception object whose owning handler sits strictly
    /// above `floor`, innermost first.
    ///
    /// Called by the exits that abandon a handler without passing its object
    /// on: the clean-exit chain (`return`, tail expression) passes `0`, and the
    /// `break` / `continue` unwind passes the enclosing loop's snapshot so a
    /// transfer that stays inside a catch handler leaves its object alone. The
    /// throw edges never call this — a `throw` of the binding is the escaping
    /// case sema leaves `binding_owned = false`, so the object is not owned
    /// here, and a rethrow re-stashes the pointer rather than freeing it.
    pub(in crate::hir_codegen) fn emit_caught_exception_frees_above_depth(
        &mut self,
        floor: usize,
    ) -> Result<(), CodegenError> {
        let len = self.state.scopes.caught_exception_owners.len();
        if len <= floor {
            return Ok(());
        }
        let pending: Vec<CaughtExceptionOwner<'ctx>> = self
            .state
            .scopes
            .caught_exception_owners
            .iter()
            .skip(floor)
            .rev()
            .copied()
            .collect();
        for owner in pending {
            emit_caught_exception_free(self, owner)?;
        }
        Ok(())
    }
}

/// Free the caught exception object a handler owns. Reads the canonical
/// exception pointer from the **same storage the binding lives in** (mirroring
/// [`bind_caught_exception`]): a sync handler's `value_slot` alloca, or an
/// async handler's coroutine-frame field — the per-invocation `value_slot`
/// alloca does not survive a suspension inside the handler, so an async catch
/// that awaited must reload from the frame. The pointer is handed to the
/// runtime `axle_exception_free`, which is null- and native-placeholder-safe,
/// so a non-class throw or a cross-call stdlib (native-placeholder) catch frees
/// nothing.
fn emit_caught_exception_free<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    owner: CaughtExceptionOwner<'ctx>,
) -> Result<(), CodegenError> {
    let raw = match owner.frame_field {
        Some(field_idx) => {
            let (frame_ty, frame_ptr) = cg.current_async_frame()?;
            let slot = cg.ir().struct_gep(
                frame_ty,
                frame_ptr,
                field_idx,
                &labels::ll_field_gep(field_idx),
            )?;
            cg.ir().load_at(slot, labels::LL_TRY_VALUE_LOAD)?
        }
        None => cg
            .ir()
            .load_at(owner.value_slot, labels::LL_TRY_VALUE_LOAD)?,
    };
    let obj = downcast::expect_ptr(raw, "caught exception value loads as a pointer")?;
    RuntimeCall::new(cg, symbol::EXCEPTION_FREE)
        .arg(obj)
        .build(labels::LL_EXCEPTION_FREE_CALL)?;
    Ok(())
}

/// Store the caught exception pointer into the catch binding's storage.
///
/// Sync function: an entry-block alloca registered in `bindings.locals`,
/// which every `Local(catch.variable)` read resolves through. Async fn:
/// `async_lowering` promoted the binding to a coroutine-frame field and
/// rewrote its reads to `frame.field#idx`, stamping that index on
/// `catch.frame_field`; store there so a resume across a suspension inside
/// the handler still observes the exception (a per-invocation alloca would
/// not survive the re-entry, and its reads would address an unwritten
/// frame slot — a segfault on the first field access).
fn bind_caught_exception<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    catch: &HirCatchClause,
    bound: Value<'ctx>,
) -> Result<(), CodegenError> {
    match catch.frame_field {
        Some(field_idx) => {
            let (frame_ty, frame_ptr) = cg.current_async_frame()?;
            let slot = cg.ir().struct_gep(
                frame_ty,
                frame_ptr,
                field_idx,
                &labels::ll_field_gep(field_idx),
            )?;
            cg.ir().store_at(slot, bound)?;
        }
        None => {
            // Every exception type lowers to the same opaque pointer, so the
            // binding alloca uses the first union member as the representative.
            let representative = catch
                .exception_types
                .first()
                .ok_or_else(|| internal_err(msg::CATCH_CLAUSE_WITHOUT_TYPE.to_string()))?;
            let catch_ty = cg.mcg.type_mapper.map(representative)?;
            let var_addr = cg.entry_slot(catch_ty, &catch.variable_name)?;
            cg.ir().store_at(var_addr, bound)?;
            cg.state
                .bindings
                .locals
                .insert(catch.variable.0, LocalSlot::Alloca(var_addr));
        }
    }
    Ok(())
}
