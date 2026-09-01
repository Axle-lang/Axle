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
use crate::hir_codegen::aggregates::coerce_enum_boundary;
use axle_codegen_kernel::Addr;

pub(in crate::hir_codegen) fn lower_variable_decl<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    local: axle_hir::LocalId,
    name: &str,
    ty: &axle_hir::HirType,
    init: Option<&axle_hir::HirExpr>,
) -> Result<(), CodegenError> {
    // The newtype is carried across the dispatcher → lowerer boundary;
    // `.0` is unwrapped only at the codegen-internal storage layers
    // (the `u32`-keyed local/cache maps), never before.
    let local_id = local.0;
    // Sema's `slot_class::run` downgrades locals that are never
    // mutated and never address-taken to `SlotClass::Direct`. With
    // no `Assign(Local(_), _)` and no `&local` anywhere in the
    // body, the init's SSA value IS the value at every read site —
    // sema scoping rejects use-before-decl outside the introducing
    // scope, so the decl's def site dominates every later read.
    // Skip the alloca + store + load chain that mem2reg would have
    // folded at -O1+; bind the SSA value directly via
    // `LocalSlot::Direct`.
    // Read the sema-stamped fields straight off `HirLocal` for the
    // current function. Bindings absent from the table (match-arm
    // binders never go through var_decl) default to `Alloca` and
    // non-owning.
    let hir_local = cg.current_local(local);
    let slot_class = hir_local
        .map(|l| l.slot_class)
        .unwrap_or(axle_hir::SlotClass::Alloca);
    let owns_ffi_string = hir_local.map(|l| l.owns_ffi_string).unwrap_or(false);
    // Force `Alloca` for owned-`AxleString` locals — the exit-path
    // free needs a stable pointer to load from, which `Direct` SSA
    // bindings don't provide.
    if matches!(slot_class, axle_hir::SlotClass::Direct) && !owns_ffi_string {
        let init_expr = init.ok_or_else(|| internal_err(msg::direct_local_no_initialiser(name)))?;
        let v = cg.lower_expr(init_expr)?;
        let v = numeric::coerce_numeric(cg, v, ty)?;
        let v = crate::hir_codegen::nullable::coerce_nullable_boundary(cg, ty, v)?;
        cg.state
            .bindings
            .locals
            .insert(local_id, slot::LocalSlot::Direct(v));
        return Ok(());
    }
    let llvm_ty = cg.mcg.type_mapper.map(ty)?;
    let alloca = cg.build_entry_alloca(llvm_ty, name)?;
    if let Some(init_expr) = init {
        let v = cg.lower_expr(init_expr)?;
        // Coerce the initialiser to the slot width — `let n : i64 = i32_expr`
        // is accepted by sema (assignability widens), but LLVM `store` needs
        // an exact-width match.
        let v = numeric::coerce_numeric(cg, v, ty)?;
        let v = crate::hir_codegen::nullable::coerce_nullable_boundary(cg, ty, v)?;
        // See `assign`: an enum-typed slot holds the wrapper, a variant
        // literal is the bare tag, and a store is one of the crossings
        // `enum_boundary` promises to cover.
        let v = coerce_enum_boundary(cg, ty, v)?;
        let store_inst = cg.typed_store(Addr::assume(alloca, llvm_ty), v, ty)?;
        // A local whose slot holds the buffer address rather than the
        // buffer (`HeapOwned<T>`, `HeapShared<T>`, `Borrow<T>`,
        // `ArenaRef<T>`, `T[]`, `ptr<T>`) caches the SSA pointer so the
        // first `arr[i]` access doesn't have to re-emit the load
        // to recover the buffer. The decl dominates every later
        // use (sema scoping); use the dominator-stable variant so
        // the entry survives across BBs. Same predicate the index
        // path's `cached_heap_pointer_payload` reads, so a type that
        // needs the load here is never one that skips it there.
        if ty.slot_holds_buffer_pointer() {
            if let inkwell::values::BasicValueEnum::PointerValue(p) = v {
                cg.record_heap_ptr_dominator_stable(HeapPtrSlot::Local(local_id), p);
            }
        }
        // Prime the per-block load cache with the init value: the
        // store we just emitted writes `v` into the alloca, and a
        // subsequent `load_local` in the same block would otherwise
        // re-emit `load i32, ptr %x` even though `v` is in hand.
        // Symmetric with the assign-side cache prime; same
        // ownership rules apply (cleared on block change, on
        // alias-leaking calls, on `&local`).
        cg.record_local_load(local_id, v);
        cg.record_pending_local_store(local_id, store_inst);
    }
    cg.state.bindings.locals.insert(
        local_id,
        slot::LocalSlot::Alloca(Addr::assume(alloca, llvm_ty)),
    );
    // Sema flagged this local as owning a malloc'd `AxleString`
    // buffer returned from a `#[axle_native]` shim — register the
    // alloca so `emit_owned_ffi_string_frees` releases it at every
    // function-exit path. The vec is read at every exit even when
    // control flow skipped the var_decl (e.g. an early `return`
    // upstream that lowered earlier), so the alloca MUST hold a
    // valid free-able pointer on every path: zero-init in the
    // entry block. `axle_string_free(null)` is a no-op.
    if owns_ffi_string {
        cg.zero_init_alloca_in_entry(alloca)?;
        cg.state.scopes.owned_ffi_strings.push(alloca);
    }
    Ok(())
}

// The constant element count of a static array is stamped on
// `HirLocal::static_buf_count` by
// `axle_sema::hir_builder::stmt::var_decl`. Codegen reads the value
// through `cg.current_local(id)` rather than mirroring it in a
// per-function map.
