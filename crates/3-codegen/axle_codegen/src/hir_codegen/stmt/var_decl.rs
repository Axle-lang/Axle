//! `let name : T = init?;` — variable declaration.
//!
//! Routes through `slot_class::run` (sema) to decide whether the
//! local lowers as a `Direct` SSA value (no alloca) or an
//! entry-block alloca + store. Pointer-typed locals also seed
//! the function-scoped heap-pointer cache so subsequent indexed
//! accesses skip a redundant `load ptr, ptr %arr`.

use axle_hir::{HirExpr, HirType, LocalId, SlotClass};

use axle_codegen_kernel::ir::{Addr, Value};

use super::{numeric, slot, HeapPtrSlot, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::nullable;
use crate::hir_codegen::read;

pub(in crate::hir_codegen) fn lower_variable_decl<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    local: LocalId,
    name: &str,
    ty: &HirType,
    init: Option<&HirExpr>,
) -> Result<(), CodegenError> {
    // The storage class and FFI-string ownership are sema stamps. A binding
    // absent from the table — a match-arm binder never goes through `var_decl`
    // — answers with the reader's safe default.
    let slot_class = read::local::slot_class(cg, local);
    let owns_ffi_string = read::local::owns_ffi_string(cg, local);

    // An owned-`AxleString` local is forced to `Alloca` whatever sema said:
    // the exit-path free needs a stable pointer to load from, which a
    // `Direct` SSA binding does not provide.
    if matches!(slot_class, SlotClass::Direct) && !owns_ffi_string {
        return bind_direct(cg, local, name, ty, init);
    }

    bind_alloca(cg, local, name, ty, init, owns_ffi_string)
}

/// Bind the initialiser's SSA value directly, with no storage at all.
///
/// Sema's `slot_class::run` downgrades a local that is never mutated and
/// never address-taken to `SlotClass::Direct`. With no `Assign(Local(_), _)`
/// and no `&local` anywhere in the body, the init's SSA value *is* the value
/// at every read site — sema scoping rejects use-before-decl outside the
/// introducing scope, so the decl's def site dominates every later read. That
/// skips the alloca + store + load chain `mem2reg` would otherwise fold.
fn bind_direct<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    local: LocalId,
    name: &str,
    ty: &HirType,
    init: Option<&HirExpr>,
) -> Result<(), CodegenError> {
    let init_expr = init.ok_or_else(|| internal_err(msg::direct_local_no_initialiser(name)))?;
    let v = lower_init(cg, init_expr, ty)?;

    // The newtype is carried across the dispatcher → lowerer boundary; `.0` is
    // unwrapped only here, at the `u32`-keyed storage layer.
    cg.state
        .bindings
        .locals
        .insert(local.0, slot::LocalSlot::Direct(v));
    Ok(())
}

/// Give the local an entry-block slot, store its initialiser into it, and
/// register the teardown an owned FFI string owes.
fn bind_alloca<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    local: LocalId,
    name: &str,
    ty: &HirType,
    init: Option<&HirExpr>,
    owns_ffi_string: bool,
) -> Result<(), CodegenError> {
    let llvm_ty = cg.mcg.type_mapper.map(ty)?;
    let slot = cg.entry_slot(llvm_ty, name)?;

    if let Some(init_expr) = init {
        store_initialiser(cg, local, slot, ty, init_expr)?;
    }

    cg.state
        .bindings
        .locals
        .insert(local.0, slot::LocalSlot::Alloca(slot));

    // Sema flagged this local as owning a malloc'd `AxleString` from a native
    // shim, so register the alloca for `emit_owned_ffi_string_frees` — read at
    // every exit, even a path that skipped this decl, hence the entry zero init.
    if owns_ffi_string {
        cg.zero_init_alloca_in_entry(slot)?;
        cg.state.scopes.owned_ffi_strings.push(slot);
    }
    Ok(())
}

/// Store the initialiser into the slot, then prime what the store made known.
fn store_initialiser<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    local: LocalId,
    slot: Addr<'ctx>,
    ty: &HirType,
    init_expr: &HirExpr,
) -> Result<(), CodegenError> {
    let v = lower_init(cg, init_expr, ty)?;
    let store_inst = cg.typed_store(slot, v, ty)?;

    // A slot holding the buffer's *address* (`HeapOwned` / `HeapShared` / `Borrow`
    // / `ArenaRef` / `T[]` / `ptr<T>`) caches the SSA pointer so the first `arr[i]`
    // skips the load; the shared `slot_holds_buffer_pointer` predicate keeps this
    // from skipping one `cached_heap_pointer_payload` needs. Dominator-stable.
    if ty.slot_holds_buffer_pointer() {
        if let Some(p) = v.as_pointer() {
            cg.record_heap_ptr_dominator_stable(HeapPtrSlot::Local(local.0), p);
        }
    }

    // Prime the per-block load cache with the value just stored, so a `load_local`
    // in the same block reuses it instead of re-emitting `load i32, ptr %x`.
    // Symmetric with the assign prime, under the same ownership rules.
    cg.record_local_load(local.0, v);
    cg.record_pending_local_store(local.0, store_inst);
    Ok(())
}

/// Lower an initialiser and bring it to the slot's own shape.
///
/// Two coercions, both needed because sema accepts what LLVM will not: `let n
/// : i64 = i32_expr` widens under assignability but a `store` needs an exact
/// width, and a `T | null` slot holding a value primitive is a tagged
/// `{ i1, T }` a bare `T` has to be lifted into.
fn lower_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    init_expr: &HirExpr,
    ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let v = cg.lower_expr(init_expr)?;
    let v = numeric::coerce_numeric(cg, v, &init_expr.ty, ty)?;
    nullable::coerce_nullable_boundary(cg, ty, v)
}
