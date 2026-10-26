//! The exception object a `catch` handler owns: binding it into the handler's
//! storage and releasing it on every exit that abandons the handler.
//!
//! Entry: a dispatch chain has matched a clause and holds the caught pointer.
//! Exit: the binding is readable, or the object has been handed to
//! `axle_exception_free`.

use axle_common::abi::symbol;
use axle_hir::HirCatchClause;

use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::Value;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::CaughtExceptionOwner;
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::hir_codegen::slot::LocalSlot;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

impl<'ctx> ProgramCodegen<'ctx, '_> {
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
pub(super) fn emit_caught_exception_free<'ctx, 'hir>(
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
pub(super) fn bind_caught_exception<'ctx, 'hir>(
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
