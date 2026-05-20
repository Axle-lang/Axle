//! `let name : T = init?;` — variable declaration.
//!
//! Routes through `slot_class::run` (sema) to decide whether the
//! local lowers as a `Direct` SSA value (no alloca) or an
//! entry-block alloca + store. Pointer-typed locals also seed
//! the function-scoped heap-pointer cache so subsequent indexed
//! accesses skip a redundant `load ptr, ptr %arr`.

use super::dispatcher;
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};

pub(in crate::hir_codegen) fn lower_variable_decl<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    local_id: u32,
    name: &str,
    ty: &axle_hir::HirType,
    init: Option<&axle_hir::HirExpr>,
) -> Result<(), CodegenError> {
    // Sema's `slot_class::run` downgrades locals that are never
    // mutated and never address-taken to `SlotClass::Direct`. With
    // no `Assign(Local(_), _)` and no `&local` anywhere in the
    // body, the init's SSA value IS the value at every read site —
    // sema scoping rejects use-before-decl outside the introducing
    // scope, so the decl's def site dominates every later read.
    // Skip the alloca + store + load chain that mem2reg would have
    // folded at -O1+; bind the SSA value directly via
    // `LocalSlot::Direct`.
    let slot_class = cg
        .state
        .bindings
        .local_slot_classes
        .get(&local_id)
        .copied()
        .unwrap_or(axle_hir::SlotClass::Alloca);
    let owns_ffi_string = cg
        .state
        .bindings
        .owned_ffi_string_locals
        .contains(&local_id);
    // Force `Alloca` for owned-`AxleString` locals — the exit-path
    // free needs a stable pointer to load from, which `Direct` SSA
    // bindings don't provide.
    if matches!(slot_class, axle_hir::SlotClass::Direct) && !owns_ffi_string {
        let init_expr = init.ok_or_else(|| internal_err(msg::direct_local_no_initialiser(name)))?;
        // See the Alloca branch below for why this populates
        // `heap_buf_sizes` — the typed-GEP optimisation depends on
        // it firing regardless of slot class.
        if let Some(n) = static_array_count(init_expr) {
            cg.state.bindings.heap_buf_sizes.insert(local_id, n);
        }
        let v = dispatcher::lower_expr(cg, init_expr)?;
        let v = super::numeric::coerce_numeric(cg, v, ty)?;
        cg.state
            .bindings
            .locals
            .insert(local_id, super::slot::LocalSlot::Direct(v));
        return Ok(());
    }
    let llvm_ty = cg.mcg.type_mapper.map(ty)?;
    let alloca = cg.build_entry_alloca(llvm_ty, name)?;
    if let Some(init_expr) = init {
        // Track the static buffer size of heap-backed arrays so
        // `mem::index::compute_index_gep` can emit a typed `[N x T]`
        // GEP instead of a flat byte/elem GEP. The typed shape
        // preserves the size info that SCEV / IndVarSimplify need to
        // widen i32 inductions to i64 + tighten the LV cost model.
        if let Some(n) = static_array_count(init_expr) {
            cg.state.bindings.heap_buf_sizes.insert(local_id, n);
        }
        let v = dispatcher::lower_expr(cg, init_expr)?;
        // Coerce the initialiser to the slot width — `let n : i64 = i32_expr`
        // is accepted by sema (assignability widens), but LLVM `store` needs
        // an exact-width match.
        let v = super::numeric::coerce_numeric(cg, v, ty)?;
        let store_inst = cg.typed_store(alloca, v, ty)?;
        // Heap-typed locals (`HeapOwned<T>`, `HeapShared<T>`,
        // `Borrow<T>`, `ArenaRef<T>`) cache the SSA pointer so the
        // first `arr[i]` access doesn't have to re-emit the load
        // to recover the buffer. The decl dominates every later
        // use (sema scoping); use the dominator-stable variant so
        // the entry survives across BBs.
        if ty.is_pointer_like() {
            if let inkwell::values::BasicValueEnum::PointerValue(p) = v {
                cg.record_heap_ptr_dominator_stable(super::HeapPtrSlot::Local(local_id), p);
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
    cg.state
        .bindings
        .locals
        .insert(local_id, super::slot::LocalSlot::Alloca(alloca));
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

/// Peek the constant element-count of a heap-array init expression,
/// or `None` for any other shape. Recognises `T[N]` / `T[N](v)`
/// (`ArrayRepeat` with a literal count) and `malloc<T>(N)`
/// (`MallocArray` with a literal count). Falls through cleanly on
/// runtime-sized counts and non-array initialisers.
fn static_array_count(init: &axle_hir::HirExpr) -> Option<u64> {
    use axle_hir::HirExprKind;
    let count_expr = match &init.kind {
        HirExprKind::ArrayRepeat { count, .. } => count,
        HirExprKind::MallocArray(m) => &m.count,
        _ => return None,
    };
    if let HirExprKind::IntLiteral(n) = count_expr.kind {
        if n >= 0 {
            return Some(n as u64);
        }
    }
    None
}
