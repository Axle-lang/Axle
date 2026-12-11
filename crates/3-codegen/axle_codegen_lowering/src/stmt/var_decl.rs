//! `let name : T = init?;` — variable declaration.
//!
//! Sema's `slot_class::run` decides whether the local lowers as a `Direct` SSA
//! value (no alloca) or an entry-block alloca + store. Pointer-typed locals also
//! seed the function-scoped heap-pointer cache so later indexed accesses skip a
//! redundant `load ptr, ptr %arr`.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::SlotClass;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::ir::{Addr, Value};

use super::{slot, HeapPtrSlot, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::{nullable, read};

/// The declaration a variable lowering binds: the local, how it reads in
/// diagnostics and labels, its type, and the optional initialiser.
#[derive(Clone, Copy)]
pub(crate) struct LocalBinding<'a> {
    /// The local being introduced.
    pub local: LocalId,
    /// Source name, used as the slot's label.
    pub name: &'a str,
    /// Declared type of the local.
    pub ty: &'a HirType,
    /// Initialiser expression, absent for a bare declaration.
    pub init: Option<&'a HirExpr>,
}

/// Whether a local owns a `malloc`'d `AxleString` handed back by a native shim.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FfiStringOwnership {
    Owned,
    NotOwned,
}

/// Lowers a `let` declaration into a `Direct` SSA binding or an entry-block slot.
pub(crate) fn lower_variable_decl<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    binding: LocalBinding<'_>,
) -> Result<(), CodegenError> {
    // Both are sema stamps; a binding absent from the table (a match-arm binder
    // never reaches `var_decl`) answers with the reader's default.
    let slot_class = read::local::slot_class(cg, binding.local);
    let ownership = if read::local::owns_ffi_string(cg, binding.local) {
        FfiStringOwnership::Owned
    } else {
        FfiStringOwnership::NotOwned
    };

    // An owned-`AxleString` local is forced to `Alloca`: the exit-path free needs
    // a stable pointer to load from, which a `Direct` binding lacks.
    if matches!(slot_class, SlotClass::Direct) && ownership == FfiStringOwnership::NotOwned {
        return bind_direct(cg, binding);
    }

    bind_alloca(cg, binding, ownership)
}

/// Binds the initialiser's SSA value directly, with no storage at all.
///
/// Sema's `slot_class::run` stamps `SlotClass::Direct` on a local that is never
/// mutated and never address-taken. With no `Assign(Local(_), _)` and no
/// `&local` in the body, the init's SSA value *is* the value at every read site,
/// and the def site dominates every later read because sema scoping rejects
/// use-before-decl. That skips the alloca + store + load chain `mem2reg` would
/// otherwise fold.
fn bind_direct<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    binding: LocalBinding<'_>,
) -> Result<(), CodegenError> {
    let init_expr = binding
        .init
        .ok_or_else(|| internal_err(msg::direct_local_no_initialiser(binding.name)))?;
    let v = lower_init(cg, init_expr, binding.ty)?;

    // The `u32`-keyed storage layer is the one place the id is unwrapped.
    cg.state
        .bindings
        .locals
        .insert(binding.local.0, slot::LocalSlot::Direct(v));
    Ok(())
}

/// Gives the local an entry-block slot, stores its initialiser into it, and
/// registers the teardown an owned FFI string owes.
fn bind_alloca<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    binding: LocalBinding<'_>,
    ownership: FfiStringOwnership,
) -> Result<(), CodegenError> {
    let llvm_ty = cg.mcg.type_mapper.map(binding.ty)?;
    let slot = cg.entry_slot(llvm_ty, binding.name)?;

    store_initialiser(cg, binding, slot)?;

    cg.state
        .bindings
        .locals
        .insert(binding.local.0, slot::LocalSlot::Alloca(slot));

    // Registered for `emit_owned_ffi_string_frees`, which reads the slot at every
    // exit, even one that skipped this declaration: hence the entry zero init.
    if ownership == FfiStringOwnership::Owned {
        cg.zero_init_alloca_in_entry(slot)?;
        cg.state.scopes.owned_ffi_strings.push(slot);
    }
    Ok(())
}

/// Stores the initialiser into the slot, then primes the caches the store made known.
fn store_initialiser<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    binding: LocalBinding<'_>,
    slot: Addr<'ctx>,
) -> Result<(), CodegenError> {
    let LocalBinding {
        local,
        ty,
        init: Some(init_expr),
        ..
    } = binding
    else {
        return Ok(());
    };
    let v = lower_init(cg, init_expr, ty)?;
    let store_inst = cg.typed_store(slot, v, ty)?;

    // A slot holding the buffer's *address* caches the SSA pointer so the first
    // `arr[i]` of this block skips the load; the shared `slot_holds_buffer_pointer`
    // predicate keeps this in step with `cached_heap_pointer_payload`. The entry
    // is this block's only: a later block may sit on a loop path that re-binds
    // the slot, and its reads are emitted before the store that does.
    if ty.slot_holds_buffer_pointer() {
        if let Some(p) = v.as_pointer() {
            cg.record_heap_ptr(HeapPtrSlot::Local(local.0), p);
        }
    }

    // A `load_local` in the same block reuses the value just stored, as after an
    // assignment.
    cg.record_local_load(local.0, v);
    cg.record_pending_local_store(local.0, store_inst);
    Ok(())
}

/// Lowers an initialiser and brings it to the slot's own shape.
///
/// The width is already the slot's: sema casts a narrower value where it lowers
/// it against the declaration. What is left is the `null` literal, which no
/// cast wraps, in a slot whose `T | null` is the tagged `{ i1, T }` pair.
fn lower_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    init_expr: &HirExpr,
    ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let v = cg.lower_expr(init_expr)?;
    nullable::lift_into_slot(cg, ty, &init_expr.ty, v)
}
