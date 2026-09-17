//! `throw expr;` statement lowering.

use axle_common::abi::{
    symbol, EXCEPTION_CLASS_ID_KIND, EXCEPTION_MESSAGE_FIELD_INDEX, NO_CLASS_ID,
};
use axle_hir::{HirThrowStmt, HirType};

use axle_codegen_kernel::ir::{Int, Pointer};

use super::unwind::emit_unwind_terminator;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::cleanup::unwind_chain;
use crate::hir_codegen::expr::leaves::string_literal::intern_cstring;
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::hir_codegen::{read, ProgramCodegen};
use crate::labels;

// The native-throw message load reads from the exception pointer's base
// (a bare load, no GEP). That is correct only while `message` is field 0.
// Two independent tripwires guard a reorder: this assert fires if the
// shared field-index constant ever changes, and the runtime's
// `offset_of!(ExceptionPayload, message) == 0` fires if the field
// physically moves. Either failure signals this bare load must grow a
// GEP at the new index.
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
        // ── Try-scope dispatch path ──────────────────────────────
        // Control stays in the same function; the dispatch BB
        // takes over. The cleanups and the arena rewind must NOT
        // fire here — the enclosing `try` englobes them, and the
        // arena is only torn down at function exit. This mirrors
        // how `lower_block` handles a `break` (control flows out
        // of a child scope without quitting the function).
        //
        // Emit only the cleanups pushed *inside* the try body
        // (above the try's snapshot depth). Cleanups from
        // `synchronized` blocks englobing the try fire on their
        // own normal-fall-through or on a later function-leaving
        // unwind — emitting them here would cause a double-unlock
        // when control eventually exits the synchronized scope.
        // Run the `finally` body of every construct being abandoned
        // between this throw and the target try-scope — e.g. a throw
        // escaping a catch body, whose own try-scope was already
        // popped. For a throw directly in the try body this is a no-op
        // (that finally runs via the dispatch / rethrow blocks).
        cg.emit_finallies_above_depth(scope.finally_depth)?;
        if cg.current_block_is_terminated() {
            return Ok(());
        }
        cg.emit_cleanups_above_depth(scope.cleanup_depth)?;
        return scope.store_and_branch(cg, ptr, class_id_const(cg, class_id));
    }

    // ── Abort path ───────────────────────────────────────────────
    // The runtime never returns. Flush the cleanups and reset the
    // arena before the call, mirroring `lower_return` so a
    // `synchronized` lock is released before the program aborts.
    // Without this, an uncaught throw silently skips the unlock
    // even though the source-level expectation matches a `return`.
    //
    // Run every active `finally` first — the throw is leaving the whole
    // function with no try-scope to catch it. A finally that exits
    // abruptly supersedes this throw (the block is then terminated).
    cg.emit_finallies_above_depth(0)?;
    if cg.current_block_is_terminated() {
        return Ok(());
    }
    unwind_chain::run(cg)?;
    // Cross-module class identity: a throw of a stdlib exception
    // class compiled into stdlib bitcode carries the **stdlib
    // module**'s local `TypeId`. User-program `catch` clauses see
    // the user-program's own `TypeId` for the same class — the two
    // don't match, so the catch falls through to
    // `axle_unhandled_exception`. Routing through
    // `axle_native_throw(name, message)` shifts class-id resolution to
    // the runtime's name→id registry (populated by `main`'s class
    // prologue), so the catch matches by name regardless of which
    // module emitted the throw. Only stdlib exception classes need
    // this — user-defined exception classes are defined in the
    // user's own program and use the same id on both sides.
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
        .arg(name_ptr)
        .arg(message)
        .build(labels::LL_THROW_CALL)?;
    if value_owned {
        RuntimeCall::new(cg, symbol::EXCEPTION_FREE)
            .arg(value)
            .build(labels::LL_EXCEPTION_FREE_CALL)?;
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

/// Stash via `__axle_throw` and emit the matching abort terminator
/// (`axle_unhandled_exception` + `unreachable`). Used when the throw
/// has no enclosing try-scope to land in — cleanups must be flushed
/// by the caller before invoking this.
pub(super) fn emit_runtime_throw<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
    class_id: Option<u32>,
) -> Result<(), CodegenError> {
    emit_runtime_stash(cg, ptr, class_id)?;
    emit_unwind_terminator(cg)
}
