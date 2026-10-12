//! `throw expr;` statement lowering.

use axle_common::abi::{
    symbol, EXCEPTION_CLASS_ID_KIND, EXCEPTION_MESSAGE_FIELD_INDEX, NO_CLASS_ID,
};
use axle_hir::{HirThrowStmt, HirType};

use axle_codegen_kernel::ir::{Int, Pointer};

use super::post_call_check::take_exception_into_ssa;
use super::unwind::{emit_failure_exit, emit_unwind_terminator};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::cleanup::steps;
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
    let value = &throw.value;
    let v = cg.lower_expr(value)?;
    let ptr = v
        .as_pointer()
        .ok_or_else(|| internal_err(msg::throw_operand_not_pointer(v.repr())))?;
    let class_id = throw.thrown_class.map(|t| t.0);

    if let Some(scope) = cg.state.scopes.try_catch_stack.last().copied() {
        // Try-scope dispatch: control stays in the function and its dispatch
        // block takes over, as `lower_block` handles a `break` — the enclosing
        // `try` englobes the cleanups and arena rewind, so only what was pushed
        // inside the try body is emitted.
        //
        // Every active `finally` between here and the target runs first: a
        // throw leaving a catch body abandons a construct whose scope is
        // already popped, so the dispatch blocks cannot reach its finally. For
        // a throw directly in the try body this is a no-op.
        cg.emit_finallies_above_depth(scope.finally_depth)?;
        if cg.current_block_is_terminated() {
            return Ok(());
        }
        cg.emit_cleanups_above_depth(scope.cleanup_depth)?;
        // A `throw` out of a catch body abandons the handlers inside this try,
        // so their caught objects are released; a rethrow pushed no owner, and a
        // throw routed to a `try` nested in the handler sits below the floor.
        cg.emit_caught_exception_frees_above_depth(scope.caught_exception_depth)?;
        return scope.store_and_branch(cg, ptr, class_id_const(cg, class_id));
    }

    // Abort path: the runtime call never returns. Cleanups and the arena rewind
    // flush first, as in `lower_return` — an uncaught throw still releases a
    // `synchronized` lock — and every active `finally` runs before the throw.
    cg.emit_finallies_above_depth(0)?;
    if cg.current_block_is_terminated() {
        return Ok(());
    }
    steps::emit(cg)?;
    // Cross-module class identity: a stdlib exception compiled into bitcode
    // carries the stdlib module's local `TypeId`, which never matches the user
    // `catch`'s own. `axle_native_throw(name, message)` resolves the id by name.
    if let Some(name) = stdlib_exception_name(cg, &value.ty) {
        return emit_native_throw_and_unwind(cg, &name, ptr, throw.value_owned);
    }
    emit_runtime_throw(cg, ptr, class_id)
}

/// Return the class name if `ty` refers to a stdlib exception class
/// in the current program — the catch dispatch's cross-module id
/// canonicalisation pivots on this.
fn stdlib_exception_name<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    ty: &HirType,
) -> Option<String> {
    let id = match ty {
        HirType::User(id) => *id,
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::HeapWeak(inner)
        | HirType::Borrow(inner)
        | HirType::ArenaRef(inner, _)
        | HirType::Nullable(inner) => return stdlib_exception_name(cg, inner),
        _ => return None,
    };
    if !read::class::is_stdlib_exception(cg, id) {
        return None;
    }
    read::class::exception_name(cg, id).map(str::to_owned)
}

/// Call `axle_native_throw(class_name, message)` and emit the matching
/// abort terminator. The runtime looks up the class id from its name→id
/// registry (populated by `main`'s class prologue), so the throw carries
/// the **user-side** class id regardless of which module emitted the
/// call. The `message` is loaded from the constructed exception's
/// `message` field (offset 0, mirroring `ExceptionPayload { message,
/// type_id }`) so the catch handler's `e.message` reads back the real
/// text instead of an empty string.
///
/// The one throw lowering that hands no pointer on — the `catch` downstream
/// binds the runtime's own per-thread placeholder — so this is the last place
/// the instance can be released, which `value_owned` says the frame may do.
/// Through `axle_exception_free` rather than a bare free: a re-thrown binding
/// *is* that placeholder, which the runtime door skips and `free` would corrupt.
fn emit_native_throw_and_unwind<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class_name: &str,
    value: Pointer<'ctx>,
    value_owned: bool,
) -> Result<(), CodegenError> {
    let name_ptr = intern_cstring(cg, class_name, labels::LL_CSTR)?;
    let ptr_ty = cg.pointer_type();
    let message = cg.ir().load(ptr_ty, value, labels::LL_THROW_MSG)?;
    RuntimeCall::new(cg, symbol::NATIVE_THROW)
        .arg(name_ptr.as_c_arg())
        .arg(message)
        .build(labels::LL_THROW_CALL)?;
    if value_owned {
        RuntimeCall::new(cg, symbol::EXCEPTION_FREE)
            .arg(value)
            .build(labels::LL_EXCEPTION_FREE_CALL)?;
    }
    // The runtime armed its own slot; a tagged frame reports through its record,
    // so the failure is moved there before the frame returns.
    if cg.current_fn_takes_failure_slot() {
        let (armed, class_id) = take_exception_into_ssa(cg)?;
        return emit_failure_exit(cg, armed, class_id);
    }
    emit_unwind_terminator(cg)
}

/// The class id an exception carries, at the width [`EXCEPTION_CLASS_ID_KIND`]
/// declares — [`NO_CLASS_ID`] when sema resolved none, which is a non-class
/// throw or a native one the registry does not know.
///
/// Minted through the kind rather than at a locally spelled `i32`: the width is
/// `axle_throw`'s, and the sites that pass it must not be free to disagree with
/// the slot `try_layout` allocates for the same value.
fn class_id_const<'ctx>(cg: &ProgramCodegen<'ctx, '_>, class_id: Option<u32>) -> Int<'ctx> {
    let id = class_id.unwrap_or(NO_CLASS_ID);
    cg.ir()
        .const_of_kind(EXCEPTION_CLASS_ID_KIND, i128::from(id))
}

/// Stash `(ptr, class_id)` into the runtime thread-local slots via
/// `__axle_throw`. Non-terminal — returns normally so the caller
/// chains its own propagation/abort terminator (`emit_unwind_terminator`).
pub(super) fn emit_runtime_stash<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
    class_id: Option<u32>,
) -> Result<(), CodegenError> {
    let class_const = class_id_const(cg, class_id);
    RuntimeCall::new(cg, symbol::THROW)
        .arg(ptr)
        .arg(class_const)
        .build(labels::LL_THROW_CALL)?;
    Ok(())
}

/// Hand the failure out of the frame: a tagged frame writes its failure record
/// and returns the tag, any other stashes via `__axle_throw` and emits the
/// matching terminator (`axle_unhandled_exception` + `unreachable` in `main`). Used when the throw
/// has no enclosing try-scope to land in — cleanups must be flushed
/// by the caller before invoking this.
pub(super) fn emit_runtime_throw<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
    class_id: Option<u32>,
) -> Result<(), CodegenError> {
    if cg.current_fn_takes_failure_slot() {
        let class_const = class_id_const(cg, class_id);
        return emit_failure_exit(cg, ptr, class_const);
    }
    emit_runtime_stash(cg, ptr, class_id)?;
    emit_unwind_terminator(cg)
}
