//! `let name : T = init?;` — variable declaration.
//!
//! Routes through `slot_class::run` (sema) to decide whether the
//! local lowers as a `Direct` SSA value (no alloca) or an
//! entry-block alloca + store. Pointer-typed locals also seed
//! the function-scoped heap-pointer cache so subsequent indexed
//! accesses skip a redundant `load ptr, ptr %arr`.

use super::ProgramCodegen;
use super::{numeric, slot, HeapPtrSlot};
use crate::error::{internal_err, msg, CodegenError};
use axle_codegen_kernel::Addr;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, PointerValue};

pub(in crate::hir_codegen) fn lower_variable_decl<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    local: axle_hir::LocalId,
    name: &str,
    ty: &axle_hir::HirType,
    init: Option<&axle_hir::HirExpr>,
) -> Result<(), CodegenError> {
    // Read the sema-stamped fields straight off `HirLocal` for the current
    // function. A binding absent from the table — a match-arm binder never
    // goes through `var_decl` — defaults to `Alloca` and non-owning.
    let hir_local = cg.current_local(local);
    let slot_class = hir_local
        .map(|l| l.slot_class)
        .unwrap_or(axle_hir::SlotClass::Alloca);
    let owns_ffi_string = hir_local.map(|l| l.owns_ffi_string).unwrap_or(false);

    // An owned-`AxleString` local is forced to `Alloca` whatever sema said:
    // the exit-path free needs a stable pointer to load from, which a
    // `Direct` SSA binding does not provide.
    if matches!(slot_class, axle_hir::SlotClass::Direct) && !owns_ffi_string {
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
/// skips the alloca + store + load chain `mem2reg` would have folded at
/// `-O1`, at `-O0` too.
fn bind_direct<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    local: axle_hir::LocalId,
    name: &str,
    ty: &axle_hir::HirType,
    init: Option<&axle_hir::HirExpr>,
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
    local: axle_hir::LocalId,
    name: &str,
    ty: &axle_hir::HirType,
    init: Option<&axle_hir::HirExpr>,
    owns_ffi_string: bool,
) -> Result<(), CodegenError> {
    let llvm_ty = cg.mcg.type_mapper.map(ty)?;
    let alloca = cg.build_entry_alloca(llvm_ty, name)?;

    if let Some(init_expr) = init {
        store_initialiser(cg, local, alloca, llvm_ty, ty, init_expr)?;
    }

    cg.state.bindings.locals.insert(
        local.0,
        slot::LocalSlot::Alloca(Addr::assume(alloca, llvm_ty)),
    );

    // Sema flagged this local as owning a malloc'd `AxleString` buffer
    // returned from a `#[axle_native]` shim, so the alloca is registered for
    // `emit_owned_ffi_string_frees` to release at every function exit. That
    // vec is read at every exit even on a path that skipped this decl — an
    // early `return` lowered upstream — so the slot must hold a free-able
    // pointer on *every* path: hence the entry-block zero-init.
    // `axle_string_free(null)` is a no-op.
    if owns_ffi_string {
        cg.zero_init_alloca_in_entry(alloca)?;
        cg.state.scopes.owned_ffi_strings.push(alloca);
    }
    Ok(())
}

/// Store the initialiser into the slot, then prime what the store made known.
fn store_initialiser<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    local: axle_hir::LocalId,
    alloca: PointerValue<'ctx>,
    llvm_ty: BasicTypeEnum<'ctx>,
    ty: &axle_hir::HirType,
    init_expr: &axle_hir::HirExpr,
) -> Result<(), CodegenError> {
    let v = lower_init(cg, init_expr, ty)?;
    let store_inst = cg.typed_store(Addr::assume(alloca, llvm_ty), v, ty)?;

    // A local whose slot holds the buffer's *address* rather than the buffer
    // (`HeapOwned<T>`, `HeapShared<T>`, `Borrow<T>`, `ArenaRef<T>`, `T[]`,
    // `ptr<T>`) caches the SSA pointer, so the first `arr[i]` does not re-emit
    // the load that recovers it. The decl dominates every later use (sema
    // scoping), hence the dominator-stable variant, which survives across
    // blocks. This is the same predicate the index path's
    // `cached_heap_pointer_payload` reads, so a type that needs the load there
    // is never one that skips it here.
    if ty.slot_holds_buffer_pointer() {
        if let BasicValueEnum::PointerValue(p) = v {
            cg.record_heap_ptr_dominator_stable(HeapPtrSlot::Local(local.0), p);
        }
    }

    // Prime the per-block load cache with the value just stored: a
    // `load_local` in the same block would otherwise re-emit `load i32, ptr
    // %x` with `v` already in hand. Symmetric with the assign-side prime, and
    // under the same ownership rules — cleared on a block change, on an
    // alias-leaking call, and on `&local`.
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
    init_expr: &axle_hir::HirExpr,
    ty: &axle_hir::HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let v = cg.lower_expr(init_expr)?;
    let v = numeric::coerce_numeric(cg, v, ty)?;
    crate::hir_codegen::nullable::coerce_nullable_boundary(cg, ty, v)
}

// The constant element count of a static array is stamped on
// `HirLocal::static_buf_count` by
// `axle_sema::hir_builder::stmt::var_decl`. Codegen reads the value
// through `cg.current_local(id)` rather than mirroring it in a
// per-function map.
