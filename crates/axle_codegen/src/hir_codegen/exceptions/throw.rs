//! `throw expr;` statement lowering.

use super::super::ctx::cleanup::unwind_chain;
use super::super::expr::leaves::string_literal::intern_cstring;
use super::super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::super::ProgramCodegen;
use super::unwind::emit_unwind_terminator;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_common::abi::symbol;
use axle_hir::{HirThrowStmt, HirType, HirTypeDef};
use inkwell::values::{BasicValueEnum, PointerValue};

pub(in crate::hir_codegen) fn lower_throw<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    throw: &HirThrowStmt,
) -> Result<(), CodegenError> {
    let value = &throw.value;
    let v = cg.lower_expr(value)?;
    let ptr = match v {
        BasicValueEnum::PointerValue(p) => p,
        other => {
            return Err(internal_err(msg::throw_operand_not_pointer(
                other.get_type(),
            )));
        }
    };
    let class_id = throw.thrown_class.map(|t| t.0);

    if let Some(scope) = cg.state.scopes.try_catch_stack.last().copied() {
        // ── Try-scope dispatch path ──────────────────────────────
        // Control stays in the same function; the dispatch BB
        // takes over. Defers and the arena reset must NOT fire
        // here — the enclosing `try` englobes them, and the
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
        cg.emit_cleanups_above_depth(scope.cleanup_depth)?;
        let class_const = cg
            .context
            .i32_type()
            .const_int(class_id.unwrap_or(u32::MAX) as u64, false);
        return scope.store_and_branch(cg, ptr, class_const);
    }

    // ── Abort path ───────────────────────────────────────────────
    // The runtime never returns. Flush cleanups + defers and
    // reset the arena before the call, mirroring `lower_return`
    // so a `defer free(p);` reliably fires before the program
    // aborts. Without this, an uncaught throw silently skips
    // `free(p)` even though the source-level expectation matches
    // a `return`.
    unwind_chain::run(cg)?;
    // Cross-module class identity: a throw of a stdlib exception
    // class compiled into stdlib bitcode carries the **stdlib
    // module**'s local `TypeId`. User-program `catch` clauses see
    // the user-program's own `TypeId` for the same class — the two
    // don't match, so the catch falls through to
    // `axle_unhandled_exception`. Routing through
    // `axle_native_throw(name, "", 0)` shifts class-id resolution to
    // the runtime's name→id registry (populated by `main`'s class
    // prologue), so the catch matches by name regardless of which
    // module emitted the throw. Only stdlib exception classes need
    // this — user-defined exception classes are defined in the
    // user's own program and use the same id on both sides.
    if let Some(name) = stdlib_exception_name(cg, &value.ty) {
        return emit_native_throw_and_unwind(cg, &name);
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
        | HirType::Borrow(inner)
        | HirType::ArenaRef(inner, _)
        | HirType::Nullable(inner) => return stdlib_exception_name(cg, inner),
        _ => return None,
    };
    if !cg.hir.stdlib_exception_classes.contains(&id) {
        return None;
    }
    match cg.hir.types.get(id.0 as usize) {
        Some((_, HirTypeDef::Class { name, .. })) => Some(name.clone()),
        _ => None,
    }
}

/// Call `axle_native_throw(class_name, "", 0)` and emit the matching
/// abort terminator. The runtime looks up the class id from its
/// name→id registry (populated by `main`'s class prologue), so the
/// throw carries the **user-side** class id regardless of which
/// module emitted the call.
fn emit_native_throw_and_unwind<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class_name: &str,
) -> Result<(), CodegenError> {
    let name_ptr = intern_cstring(cg, class_name, labels::LL_CSTR)?;
    let empty_ptr = intern_cstring(cg, "", labels::LL_CSTR)?;
    RuntimeCall::new(cg, symbol::NATIVE_THROW, RuntimeReturn::Void)
        .arg_ptr(name_ptr)
        .arg_ptr(empty_ptr)
        .build(labels::LL_THROW_CALL)?;
    emit_unwind_terminator(cg)
}

/// Stash `(ptr, class_id)` into the runtime thread-local slots via
/// `__axle_throw`. Non-terminal — returns normally so the caller
/// chains its own propagation/abort terminator (`emit_unwind_terminator`).
pub(super) fn emit_runtime_stash<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: PointerValue<'ctx>,
    class_id: Option<u32>,
) -> Result<(), CodegenError> {
    let i32_ty = cg.context.i32_type();
    let class_const = i32_ty.const_int(class_id.unwrap_or(u32::MAX) as u64, false);
    RuntimeCall::new(cg, symbol::THROW, RuntimeReturn::Void)
        .arg_ptr(ptr)
        .arg(
            inkwell::values::BasicMetadataValueEnum::IntValue(class_const),
            inkwell::types::BasicMetadataTypeEnum::IntType(i32_ty),
        )
        .build(labels::LL_THROW_CALL)?;
    Ok(())
}

/// Stash via `__axle_throw` and emit the matching abort terminator
/// (`axle_unhandled_exception` + `unreachable`). Used when the throw
/// has no enclosing try-scope to land in — cleanups must be flushed
/// by the caller before invoking this.
pub(super) fn emit_runtime_throw<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: PointerValue<'ctx>,
    class_id: Option<u32>,
) -> Result<(), CodegenError> {
    emit_runtime_stash(cg, ptr, class_id)?;
    emit_unwind_terminator(cg)
}
