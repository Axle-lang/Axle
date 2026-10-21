//! `throw expr;` lowering: where the thrown object goes next.
//!
//! Entry: the operand lowers to a pointer to the exception instance. Exit: the
//! current block is terminated — a branch into the nearest `try`'s dispatch, a
//! failure record returned by a tagged frame, or the unwind terminator after the
//! runtime has stashed the object.

use axle_common::abi::{
    symbol, EXCEPTION_CLASS_ID_KIND, EXCEPTION_MESSAGE_FIELD_INDEX, NO_CLASS_ID,
};
use axle_hir::{HirThrowStmt, TypeId};

use axle_codegen_kernel::ir::{Int, Pointer};

use super::post_call_check::take_exception_into_ssa;
use super::unwind::{emit_failure_exit, emit_unwind_terminator};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::cleanup::steps;
use crate::hir_codegen::ctx::{PendingException, TryScope};
use crate::hir_codegen::expr::leaves::string_literal::intern_cstring;
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::hir_codegen::{read, ProgramCodegen};
use crate::labels;

// The native-throw message load reads from the exception pointer's base (a bare
// load, no GEP), correct only while `message` is field 0. Two tripwires guard a
// reorder: this assert on the field-index constant, and the runtime's
// `offset_of!(ExceptionPayload, message) == 0`.
const _: () = assert!(EXCEPTION_MESSAGE_FIELD_INDEX == 0);

pub(in crate::hir_codegen) fn lower_throw<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    throw: &HirThrowStmt,
) -> Result<(), CodegenError> {
    let thrown = Thrown::lowered(cg, throw)?;
    match cg.state.scopes.innermost_try() {
        Some(scope) => thrown.enter(cg, scope),
        None => thrown.abort(cg),
    }
}

/// The instance a `throw` raises, with what the routes below need to know of it.
struct Thrown<'ctx> {
    object: Pointer<'ctx>,
    /// The class sema resolved; `None` for a non-class throw.
    class_id: Option<TypeId>,
    /// The frame owns the instance, so it may release it where it hands none on.
    owned: bool,
}

impl<'ctx> Thrown<'ctx> {
    fn lowered(
        cg: &mut ProgramCodegen<'ctx, '_>,
        throw: &HirThrowStmt,
    ) -> Result<Self, CodegenError> {
        let value = cg.lower_expr(&throw.value)?;
        let object = value
            .as_pointer()
            .ok_or_else(|| internal_err(msg::throw_operand_not_pointer(value.repr())))?;
        Ok(Self {
            object,
            class_id: throw.thrown_class,
            owned: throw.value_owned,
        })
    }

    /// The class id at the width [`EXCEPTION_CLASS_ID_KIND`] declares, so every
    /// site passing it agrees with the slot `try_layout` allocates for it —
    /// [`NO_CLASS_ID`] when sema resolved none.
    fn class_id_value(&self, cg: &ProgramCodegen<'ctx, '_>) -> Int<'ctx> {
        let id = self.class_id.map_or(NO_CLASS_ID, |class| class.0);
        cg.ir()
            .const_of_kind(EXCEPTION_CLASS_ID_KIND, i128::from(id))
    }

    /// Land in the enclosing `try`: control stays in the function and the scope's
    /// dispatch block takes over, so only what was pushed inside the try body is
    /// emitted here.
    fn enter(
        &self,
        cg: &mut ProgramCodegen<'ctx, '_>,
        scope: TryScope<'ctx>,
    ) -> Result<(), CodegenError> {
        // A throw leaving a catch body abandons a construct whose scope is already
        // popped, so its dispatch blocks cannot reach the `finally`: every one
        // between here and the target runs first. In the try body itself this is a
        // no-op.
        cg.emit_finallies_above_depth(scope.finally_depth)?;
        if cg.current_block_is_terminated() {
            return Ok(());
        }
        cg.emit_cleanups_above_depth(scope.cleanup_depth)?;
        // The handlers of this `try` are abandoned, so their caught objects are
        // released; a rethrow pushed no owner, and a throw routed to a `try`
        // nested in the handler sits below the floor.
        cg.emit_caught_exception_frees_above_depth(scope.caught_exception_depth)?;
        // A `throw` registers no exit release: the list it would owe is not built
        // for one, so it owes nothing.
        let exception = PendingException {
            object: self.object,
            class_id: self.class_id_value(cg),
            exit_release: cg.owes_nothing_selector(),
        };
        scope.receive(cg, exception)
    }

    /// Leave the frame: no `try` encloses the throw. Cleanups flush first, as in
    /// `lower_return` — an uncaught throw still releases a `synchronized` lock —
    /// and every active `finally` runs before the throw.
    ///
    /// A stdlib exception goes out by name: its `TypeId` in this compilation
    /// differs from the stdlib build's, so only the name identifies it to a user
    /// `catch`.
    fn abort(&self, cg: &mut ProgramCodegen<'ctx, '_>) -> Result<(), CodegenError> {
        cg.emit_finallies_above_depth(0)?;
        if cg.current_block_is_terminated() {
            return Ok(());
        }
        steps::emit(cg)?;
        match self
            .class_id
            .and_then(|class| read::class::stdlib_exception_name(cg, class))
        {
            Some(name) => self.abort_by_class_name(cg, name),
            None => self.abort_by_class_id(cg),
        }
    }

    /// `axle_native_throw(class_name, message)`: the runtime resolves the id from
    /// its name→id registry (filled by `main`'s class prologue), so the throw
    /// carries the user-side id whichever module emitted the call. The message is
    /// read from the instance's `message` field so `e.message` in the handler
    /// is the real text, not an empty string.
    ///
    /// This route hands no pointer on — the `catch` downstream binds the runtime's
    /// own per-thread placeholder — so it is the last place the instance can be
    /// released. It goes through `axle_exception_free` rather than a bare free: a
    /// re-thrown binding *is* that placeholder, which the runtime door skips and
    /// `free` would corrupt.
    fn abort_by_class_name(
        &self,
        cg: &mut ProgramCodegen<'ctx, '_>,
        class_name: &str,
    ) -> Result<(), CodegenError> {
        let name = intern_cstring(cg, class_name, labels::LL_CSTR)?;
        let pointer_type = cg.pointer_type();
        let message = cg
            .ir()
            .load(pointer_type, self.object, labels::LL_THROW_MSG)?;
        RuntimeCall::new(cg, symbol::NATIVE_THROW)
            .arg(name.as_c_arg())
            .arg(message)
            .build(labels::LL_THROW_CALL)?;
        if self.owned {
            RuntimeCall::new(cg, symbol::EXCEPTION_FREE)
                .arg(self.object)
                .build(labels::LL_EXCEPTION_FREE_CALL)?;
        }
        // The runtime armed its own slot; a tagged frame reports through its
        // record, so the failure moves there before the frame returns.
        if cg.current_fn_takes_failure_slot() {
            let (armed, class_id) = take_exception_into_ssa(cg)?;
            return emit_failure_exit(cg, armed, class_id);
        }
        emit_unwind_terminator(cg)
    }

    /// Hand the instance out with its class id: a tagged frame writes its failure
    /// record and returns the tag; any other stashes it through `__axle_throw` and
    /// ends in the unwind terminator (`axle_unhandled_exception` + `unreachable`
    /// in `main`).
    fn abort_by_class_id(&self, cg: &mut ProgramCodegen<'ctx, '_>) -> Result<(), CodegenError> {
        let class_id = self.class_id_value(cg);
        if cg.current_fn_takes_failure_slot() {
            return emit_failure_exit(cg, self.object, class_id);
        }
        RuntimeCall::new(cg, symbol::THROW)
            .arg(self.object)
            .arg(class_id)
            .build(labels::LL_THROW_CALL)?;
        emit_unwind_terminator(cg)
    }
}
