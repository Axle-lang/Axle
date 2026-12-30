//! Try-body lowering, dispatch chain, catch-handler bodies, and the
//! rethrow tail when no catch matches.

use axle_common::abi::EXCEPTION_CLASS_ID_KIND;
use axle_hir_core::ids::TypeId;

use axle_hir::stmt::{HirBlock, HirCatchClause};

use axle_codegen_llvm_kernel::compare::IntCmp;
use axle_codegen_llvm_kernel::ir::{Block, Cond, Function, Int};

use super::caught_object::{bind_caught_exception, emit_caught_exception_free};
use super::finally::{BlockAfterFinally, SiteFinally};
use super::try_layout::TryCatchLayout;
use super::unwind::rethrow_exception;
use crate::ctx::{CaughtExceptionOwner, ExitRelease, PendingException, TryScope};
use crate::error::{internal_err, msg, CodegenError};
use crate::functions::prof_hooks;
use crate::labels;
use crate::{dispatch_stmt, read, ProgramCodegen};

/// Lowers the try body under a pushed try-scope and bridges the no-exception
/// fall-through to `finally_bb` or `exit_bb`. A throw in the body reaches
/// `dispatch_bb` through the scope on the stack.
///
/// Returns the exit releases the sites routed into this scope registered, which
/// the rethrow tail needs once the exception has found no handler.
pub(super) fn emit_try_body_with_scope<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    layout: &TryCatchLayout<'ctx>,
    try_block: &HirBlock,
) -> Result<Vec<ExitRelease>, CodegenError> {
    let cleanup_depth = cg.state.scopes.cleanup_stack.len();
    let loop_depth = cg.state.scopes.loop_stack.len();
    // A throw routed to this scope releases only handlers pushed inside its try
    // body; an enclosing handler's object sits at or below this floor.
    let caught_exception_depth = cg.state.scopes.caught_exception_owners.len();
    cg.state.scopes.open_try(TryScope {
        value_slot: layout.value_slot,
        class_slot: layout.class_slot,
        exit_release_slot: layout.exit_release_slot,
        dispatch_bb: layout.dispatch_bb,
        cleanup_depth,
        loop_depth,
        caught_exception_depth,
    });
    let body_result = dispatch_stmt::lower_block(cg, try_block);
    let releases = cg.state.scopes.close_try()?;
    body_result?;
    cg.ir()
        .branch_to(layout.finally_bb.unwrap_or(layout.exit_bb))?;
    Ok(releases)
}

/// Emits the dispatch chain at `dispatch_bb`: the thrown class is loaded once
/// and compared against each catch clause in order, branching to the matching
/// handler or the next test.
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
    prof_hooks::emit_catch(cg)?;
    match (layout.rethrow_bb, catches.split_last()) {
        (Some(rethrow_bb), _) => {
            let chain = ClauseChain {
                function,
                layout,
                otherwise: rethrow_bb,
            };
            emit_clause_tests(cg, chain, catches)
        }
        (None, Some((_, earlier))) => {
            let chain = ClauseChain {
                function,
                layout,
                otherwise: layout.handler_block(earlier.len())?,
            };
            emit_clause_tests(cg, chain, earlier)
        }
        // Nothing can reach a `try` that has no clause and rethrows nothing.
        (None, None) => {
            cg.ir().unreachable()?;
            Ok(())
        }
    }
}

/// Where a run of clause tests lives and where it falls when none matches.
struct ClauseChain<'a, 'ctx> {
    function: Function<'ctx>,
    layout: &'a TryCatchLayout<'ctx>,
    otherwise: Block<'ctx>,
}

/// Tests `clauses` in order against the thrown class, falling to
/// `chain.otherwise` when none matches, and leaves the builder on it.
///
/// With no clause the entry goes straight to `otherwise` and the class is not
/// loaded, since the load exists only to be compared.
fn emit_clause_tests<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    chain: ClauseChain<'_, 'ctx>,
    clauses: &[HirCatchClause],
) -> Result<(), CodegenError> {
    let ClauseChain {
        function,
        layout,
        otherwise,
    } = chain;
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
        let test = ClassTest {
            ids: &ids,
            dispatch_idx: i,
        };
        let cond = match_any_id(cg, class_val, test)?;
        cg.ir().cond_br(cond, layout.handler_block(i)?, next_bb)?;
        cg.ir().position(next_bb);
    }
    Ok(())
}

/// Every class id a clause accepts: the union of each member's subclass set, so
/// a multi-catch `X | Y` matches a thrown class in ANY member's closure, as in
/// sema. A non-class type (sema rejects it upstream) is an internal error rather
/// than an orphaned handler block.
fn clause_class_ids<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    clause: &HirCatchClause,
) -> Result<Vec<TypeId>, CodegenError> {
    let mut ids = Vec::new();
    for ty in &clause.exception_types {
        let Some(expected) = ty.peel_class_id() else {
            return Err(internal_err(msg::CATCH_NON_CLASS_TYPE.to_string()));
        };
        ids.extend(read::class::catch_accepts(cg, expected));
    }
    Ok(ids)
}

/// The class ids one clause accepts, and the clause's position.
struct ClassTest<'a> {
    /// Never empty: `read::class::catch_accepts` includes the clause's own class.
    ids: &'a [TypeId],
    /// The clause's position, threaded into the label namespace so the clauses
    /// of one chain do not collide.
    dispatch_idx: usize,
}

/// `class_val == ids[0] || class_val == ids[1] || …` as `icmp eq` reduced with `or`.
fn match_any_id<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class_val: Int<'ctx>,
    test: ClassTest<'_>,
) -> Result<Cond<'ctx>, CodegenError> {
    let ClassTest { ids, dispatch_idx } = test;
    let mut acc: Option<Cond<'ctx>> = None;
    for (j, id) in ids.iter().enumerate() {
        let cmp = cg.ir().int_compare(
            IntCmp::Eq,
            class_val,
            cg.ir()
                .const_of_kind(EXCEPTION_CLASS_ID_KIND, i128::from(u32::from(*id))),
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

/// Fills the "no catch matched" tail: runs the `finally` body inline (the
/// pending exception is held in the slots, so it survives), then reloads the
/// slots and propagates to an outer try-scope, else out of the frame. A
/// `finally` that terminates the block (its own `return` / `throw`) supersedes
/// the in-flight exception.
pub(super) fn emit_rethrow_tail<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    layout: &TryCatchLayout<'ctx>,
    finally: SiteFinally<'_>,
    releases: Vec<ExitRelease>,
) -> Result<(), CodegenError> {
    let Some(rethrow_bb) = layout.rethrow_bb else {
        return Ok(());
    };
    cg.ir().position(rethrow_bb);
    match finally.emit_with_pending(cg, layout)? {
        BlockAfterFinally::Terminated => Ok(()),
        BlockAfterFinally::Live => {
            // Read after the `finally`: this scope is popped, so nothing it ran
            // routed into these slots.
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

/// Lowers each catch handler: binds its variable to the loaded exception
/// pointer, lowers the body, then branches to `finally_bb` or `exit_bb` unless
/// the body already terminated.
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
        // Registers the object for the exits that bypass the normal-completion
        // free below (`return`, `break`, `continue`). Only a `binding_owned`
        // handler owns it: an escaping binding is released nowhere (a leak, never
        // a dangling alias), and `throw e` is the escaping case, so the rethrow
        // re-stashes it.
        if catch.binding_owned {
            cg.state.scopes.caught_exception_owners.push(owner);
        }
        let body_result = dispatch_stmt::lower_block(cg, &catch.body);
        if catch.binding_owned {
            cg.state.scopes.pop_caught_exception_owner()?;
        }
        body_result?;
        // Frees when sema proved the caught pointer does not escape and the block
        // is live; an abrupt exit already released it through the owner stack.
        if catch.binding_owned && !cg.current_block_is_terminated() {
            emit_caught_exception_free(cg, owner)?;
        }
        cg.ir()
            .branch_to(layout.finally_bb.unwrap_or(layout.exit_bb))?;
    }
    Ok(())
}
