//! `arr[i]` lowering — read path + shared GEP computation reused
//! by `assignment::index_lvalue_ptr` so the write side can't drift.
//!
//! The interesting bits:
//!
//! * [`compute_index_gep`] dispatches on receiver type — `Array<T, N>`
//!   takes the `[0, i]` two-index GEP shape, every other pointer
//!   wrapper takes a flat `[i]` GEP on the element type.
//! * [`receiver_base_ptr`] resolves the GEP base pointer; for
//!   `Local` / `Param` receivers of heap-pointer type it routes
//!   through [`cached_heap_pointer_payload`] so the per-block
//!   `heap_ptr_cache` collapses repeated indexes into the same
//!   array within a block.
//! * [`peel_to_array`] / [`peel_pointer_element`] are the type
//!   peelers the dispatch uses to pick the right GEP shape.

use super::super::{slot, HeapPtrSlot, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, HirType};
use inkwell::values::{BasicValueEnum, PointerValue};

/// `arr[i]` — pick the GEP shape from `receiver.ty`.
///
/// Thin wrapper over [`compute_index_gep`] that loads the element.
/// Read and write paths share the same dispatcher.
pub(in crate::hir_codegen) fn index<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    idx: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let gep = compute_index_gep(cg, receiver, idx, labels::LL_ARR_TMP, labels::LL_INDEX_GEP)?;
    let storage_ty = cg.type_mapper.array_elem_storage_type(result_ty)?;
    let raw = cg
        .builder
        .build_load(storage_ty, gep, labels::LL_IDX_LOAD)?;
    super::super::array_storage::narrow_to_hir(cg, raw, result_ty)
}

/// Shared GEP computation for `arr[i]` — used by both the read
/// path ([`index`]) and the write path
/// ([`crate::hir_codegen::assignment::lvalue_ptr`] for
/// `HirLValue::Index`).
///
/// Dispatches on the HIR receiver type:
///
/// * Receiver peels to `Array<T, N>` → GEP `[0, i]` on source
///   type `[N x T]`.
/// * Receiver is any other pointer wrapper (`HeapOwned<T>`,
///   `HeapShared<T>`, `Borrow<T>`, `Nullable<T>`, `ArenaRef<T>`)
///   → GEP `[i]` on source type `T`.
///
/// Read and write share this dispatcher so the write path can't
/// diverge and emit a mismatched `[0, i]` GEP on a pointer-to-
/// scalar.
pub(in crate::hir_codegen) fn compute_index_gep<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    idx: &HirExpr,
    tmp_label: &str,
    gep_label: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let idx_val = cg.lower_expr(idx)?.into_int_value();
    let ptr = receiver_base_ptr(cg, receiver, tmp_label)?;
    let gep = unsafe {
        if let Some(arr_hir) = peel_to_array(&receiver.ty) {
            let arr_llvm = cg.type_mapper.map(arr_hir)?;
            let zero = cg.const_i32_zero();
            cg.builder
                .build_in_bounds_gep(arr_llvm, ptr, &[zero, idx_val], gep_label)?
        } else {
            let elem_hir = peel_pointer_element(&receiver.ty)
                .ok_or_else(|| internal_err(msg::index_receiver_not_indexable(&receiver.ty)))?;
            let elem_llvm = cg.type_mapper.array_elem_storage_type(elem_hir)?;
            cg.builder
                .build_in_bounds_gep(elem_llvm, ptr, &[idx_val], gep_label)?
        }
    };
    Ok(gep)
}

/// Obtain the LLVM pointer that addresses `receiver`'s backing
/// storage. For `HirExprKind::Local` / `Param` we read the alloca
/// directly from `cg.state.locals` / `cg.state.params` so writes through an
/// `arr[i] = ...` land on the original slot instead of a fresh
/// rvalue spill (which would silently discard the write).
///
/// For every other receiver shape we fall back to `lower_expr` +
/// pointer-or-spill, which is correct for reads and best-effort
/// for writes.
fn receiver_base_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    tmp_label: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    use axle_hir::HirExprKind;
    match &receiver.kind {
        // Local of a heap-pointer type stores **the pointer** in its
        // alloca, not the buffer. GEPing into the alloca directly would
        // index into the stack-resident pointer slot. Load the pointer
        // first so the subsequent GEP walks the heap buffer instead.
        // A `LocalSlot::Direct` of pointer type already IS the buffer
        // pointer — no load to elide.
        HirExprKind::Local(id) => {
            let s = *cg
                .state
                .locals
                .get(&id.0)
                .ok_or_else(|| internal_err(msg::local_not_bound("index receiver", id.0)))?;
            match s {
                slot::LocalSlot::Alloca(alloca) => {
                    cached_heap_pointer_payload(cg, &receiver.ty, alloca, HeapPtrSlot::Local(id.0))
                }
                slot::LocalSlot::Direct(v) => Ok(v.into_pointer_value()),
            }
        }
        HirExprKind::Param(id) => {
            let s = *cg
                .state
                .params
                .get(&id.0)
                .ok_or_else(|| internal_err(msg::param_not_bound("index receiver", id.0)))?;
            match s {
                slot::ParamSlot::Alloca(alloca) => {
                    cached_heap_pointer_payload(cg, &receiver.ty, alloca, HeapPtrSlot::Param(id.0))
                }
                slot::ParamSlot::Direct(v) => Ok(v.into_pointer_value()),
            }
        }
        _ => {
            let recv_val = cg.lower_expr(receiver)?;
            match recv_val {
                BasicValueEnum::PointerValue(p) => Ok(p),
                BasicValueEnum::ArrayValue(_) => {
                    cg.entry_alloca_init(recv_val.get_type(), recv_val, tmp_label)
                }
                _ => Err(internal_err(msg::index_receiver_not_indexable(
                    &receiver.ty,
                ))),
            }
        }
    }
}

/// Resolve the heap-buffer pointer that the index path will GEP
/// into, with a per-block cache for `Local` / `Param` receivers.
///
/// For heap-pointer wrappers (`HeapOwned<T>`, `HeapShared<T>`,
/// `Borrow<T>`, `ArenaRef<T>`) the alloca at `slot` holds the
/// pointer to the heap buffer, not the buffer itself — GEPing into
/// the alloca directly would index into the stack-resident pointer
/// slot. This function emits the `load ptr, ptr %slot` once per
/// basic block (no aliased stores can reach the alloca without
/// going through `addr_of` or a call, both of which trip
/// [`ProgramCodegen::clear_local_load_cache`]), so subsequent reads
/// of `arr[i]`, `arr[j]`, … reuse a single SSA pointer.
///
/// Inline arrays and scalar receivers short-circuit at the type
/// check below: there's no load to elide, so they keep the alloca
/// pointer unchanged and skip the cache machinery entirely.
fn cached_heap_pointer_payload<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver_ty: &HirType,
    slot_ptr: PointerValue<'ctx>,
    cache_key: HeapPtrSlot,
) -> Result<PointerValue<'ctx>, CodegenError> {
    if !is_heap_pointer_type(receiver_ty) {
        // Inline arrays / scalars: no load to elide, no cache entry
        // to maintain. Skip the cache machinery.
        return Ok(slot_ptr);
    }
    if let Some(cached) = cg.cached_heap_ptr(cache_key) {
        return Ok(cached);
    }
    let ptr_ty = cg.opaque_ptr_type();
    let loaded = cg
        .builder
        .build_load(ptr_ty, slot_ptr, labels::LL_HEAP_PTR_LOAD)?
        .into_pointer_value();
    cg.record_heap_ptr(cache_key, loaded);
    Ok(loaded)
}

/// `true` if reading the heap-buffer pointer behind a value of this
/// type requires a `load ptr, ptr %slot` (the alloca holds the
/// pointer, not the buffer). Lifted out of
/// [`cached_heap_pointer_payload`] so the type test stays in one
/// place — adding a future heap-pointer wrapper only edits this
/// match arm.
fn is_heap_pointer_type(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(_, _)
    )
}

/// Peel through pointer/borrow wrappers and return the innermost
/// `HirType::Array {...}` when present. Indexing a pointer-to-array
/// needs a `[0, i]` GEP on the array source; indexing a pointer-to-
/// element-T (what `malloc<T>(count)` returns) needs `[i]` on T.
fn peel_to_array(ty: &HirType) -> Option<&HirType> {
    match ty {
        HirType::Array { .. } => Some(ty),
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner) => peel_to_array(inner),
        HirType::ArenaRef(inner, _) => peel_to_array(inner),
        _ => None,
    }
}

/// Strip one pointer wrapper and return the element type, for the
/// non-array branch of [`compute_index_gep`]. `malloc<T>(count)`
/// returns `HeapOwned<T>`, `shared<T>`-borrow combinations etc. —
/// the element to GEP at `[i]` is the immediate inner type.
fn peel_pointer_element(ty: &HirType) -> Option<&HirType> {
    match ty {
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner) => Some(inner.as_ref()),
        HirType::ArenaRef(inner, _) => Some(inner.as_ref()),
        _ => None,
    }
}
