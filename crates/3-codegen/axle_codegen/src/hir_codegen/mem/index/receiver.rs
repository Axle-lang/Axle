//! GEP base-pointer resolution for `arr[i]`. Resolves the LLVM
//! pointer that addresses the receiver's backing storage, routing
//! `Local` / `Param` heap-pointer receivers through a per-block cache
//! ([`cached_heap_pointer_payload`]) so repeated indexes into the same
//! array within a block reuse a single loaded pointer.
//!
//! [`HirType::slot_holds_buffer_pointer`] gates the cached-load
//! shortcut: it names the types whose binding slot holds the buffer's
//! *address* rather than the buffer, which is the only question the
//! GEP base depends on.

use axle_hir::{HirExpr, HirExprKind, HirType};

use axle_codegen_kernel::ir::{Pointer, Value};

use super::{cached_struct_field_gep, compute_index_gep, GepPlan};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::hir_codegen::{read, slot, HeapPtrSlot, ProgramCodegen};
use crate::labels;

/// The base pointer a field **read** takes off `receiver`.
///
/// A struct stored inline in an array (`arr[i].f`, `arr[i].inner.f`) is addressed
/// in the array's own storage through [`place_base_ptr`]: lowering it as a value
/// would load the whole element and spill it just to read one member out of the
/// copy. Every other receiver takes the read fallback — lower it, then
/// pointer-or-spill — because only an array or pointer receiver can be addressed
/// as an index place, and a class element is a pointer the value path loads.
pub(in crate::hir_codegen) fn field_read_base_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    tmp_label: &str,
) -> Result<Pointer<'ctx>, CodegenError> {
    if read::place::is_inline_struct_element(cg, receiver) {
        return place_base_ptr(cg, receiver, tmp_label);
    }
    let value = cg.lower_expr(receiver)?;
    cg.as_ptr_or_spill(value, tmp_label)
}

/// Obtain the LLVM pointer that addresses `receiver`'s backing
/// storage. For `HirExprKind::Local` / `Param` we read the alloca
/// directly from `cg.state.bindings.locals` / `cg.state.bindings.params` so writes through an
/// `arr[i] = ...` land on the original slot instead of a fresh
/// rvalue spill (which would silently discard the write).
///
/// Every other receiver shape falls back to `lower_expr` + pointer-or-spill,
/// which is correct for a read: the spill holds the same bytes the load wants.
/// A write must not come here — it goes through [`place_base_ptr`], which
/// addresses the receiver's own storage instead of a copy of it.
pub(in crate::hir_codegen) fn receiver_base_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    tmp_label: &str,
) -> Result<Pointer<'ctx>, CodegenError> {
    match &receiver.kind {
        // A heap-pointer type stores **the pointer** in its alloca, not the
        // buffer, so load it before GEPing or the GEP walks the stack slot. A
        // `Direct` pointer slot already IS the buffer pointer — no load needed.
        HirExprKind::Local(id) => {
            let s = cg.resolve_local(*id, ctx_hint::INDEX_RECEIVER)?;
            match s {
                slot::LocalSlot::Alloca(a) => {
                    cached_heap_pointer_payload(cg, &receiver.ty, a.ptr(), HeapPtrSlot::Local(id.0))
                }
                slot::LocalSlot::Direct(v) => direct_slot_ptr(v, receiver),
            }
        }
        HirExprKind::Param(id) => {
            let s = cg.resolve_param(*id, ctx_hint::INDEX_RECEIVER)?;
            let alloca = match s {
                slot::ParamSlot::Direct(v) => return direct_slot_ptr(v, receiver),
                slot::ParamSlot::Alloca(a) => a.ptr(),
            };
            let key = HeapPtrSlot::Param(id.0);
            // A static inline `T[N]` param crosses the ABI as an opaque pointer,
            // so its alloca holds the caller's buffer — load it before GEPing.
            // `cached_heap_pointer_payload` loads only pointer-like receivers.
            if receiver.ty.is_static_array() {
                load_cached_heap_pointer(cg, alloca, key)
            } else {
                cached_heap_pointer_payload(cg, &receiver.ty, alloca, key)
            }
        }
        _ => {
            let recv_val = cg.lower_expr(receiver)?;
            if let Some(p) = recv_val.as_pointer() {
                return Ok(p);
            }
            if recv_val.as_array().is_some() {
                return Ok(cg
                    .entry_alloca_init(recv_val.repr(), recv_val, tmp_label)?
                    .ptr());
            }
            Err(internal_err(msg::index_receiver_not_indexable(
                &receiver.ty,
            )))
        }
    }
}

/// Resolve the pointer addressing `receiver`'s backing storage for a **write**
/// — a field store, an element store, or an `&` whose address outlives the
/// expression — recursing through any addressable receiver so the write reaches
/// the original slot. Where the read path (`mem::field`) may spill a faithful
/// *copy*, a write must land on the storage itself or the mutation is dropped.
/// Two questions, in order:
///
/// 1. **Does the receiver's slot hold a pointer to the storage** rather than
///    the storage? A `HeapOwned` / `HeapShared` / `Borrow` object, a dynamic
///    `T[]`, a `ptr<T>` — load it, and the loaded pointer *is* the address.
///    A `Local` / `Param` answers this through [`receiver_base_ptr`] instead,
///    which caches the load per block.
/// 2. Otherwise the storage sits inline, and the shape says where:
///    * `Field` (`outer.inner.x = …`) → recurse to `outer`'s storage, then GEP
///      the `inner` field, so the nested write lands in `outer`.
///    * `Index` (`arr[i].x = …`) → the element address from the shared index
///      GEP (honouring the bounds-check policy), addressed as a place too.
///    * `Deref` (`(*p).x = …`) → the dereferenced pointer is the storage.
///
/// Any other receiver lowers and falls back to pointer-or-spill, which is
/// correct for the genuine pointer receivers (`self`, a heap-returning call, a
/// global) that reach here; sema rejects by-value temporaries upstream
/// (`cannot_mutate_temporary_field`), so no observable write is lost.
pub(in crate::hir_codegen) fn place_base_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    tmp_label: &str,
) -> Result<Pointer<'ctx>, CodegenError> {
    // A `Local` / `Param` keeps its own resolution even when its type is
    // pointer-like: `receiver_base_ptr` loads the pointer *and* caches the load
    // per block, which the generic lowering below would forgo.
    if matches!(receiver.kind, HirExprKind::Local(_) | HirExprKind::Param(_)) {
        return receiver_base_ptr(cg, receiver, tmp_label);
    }
    // Anything else whose slot holds a **buffer pointer** — a `HeapOwned` /
    // `HeapShared` / `Borrow` object, a dynamic `T[]`, a `ptr<T>` — stores the
    // address of the storage rather than the storage: load it, as the read path
    // does, so `outer.inner.x = …` lands on what the slot points at.
    //
    // [`HirType::slot_holds_buffer_pointer`], not `is_pointer_like`: a dynamic
    // `T[]` answers `false` to the second and holds a pointer all the same. Asked
    // above the shape match, being a property of the receiver's type.
    if receiver.ty.slot_holds_buffer_pointer() {
        let recv_val = cg.lower_expr(receiver)?;
        return cg.as_ptr_or_spill(recv_val, tmp_label);
    }
    match &receiver.kind {
        // An inline aggregate field has no pointer to load: address it where it
        // sits, inside its parent, so the write mutates the parent.
        HirExprKind::Field(f) => {
            let st = cg.resolve_struct_type(f.origin)?;
            let base = place_base_ptr(cg, &f.receiver, tmp_label)?;
            let idx = cg.phys_field_index(f.origin, f.index);
            Ok(cached_struct_field_gep(cg, st, base, idx, &labels::ll_field_gep(idx))?.ptr())
        }
        // `outer[i].f = …` / `outer[i][j] = …`: the inner index is addressed as
        // a place too, or the write lands in a copy of `outer[i]`.
        HirExprKind::Index(i) => index_place_ptr(
            cg,
            super::IndexAccess {
                receiver: &i.receiver,
                idx: &i.idx,
                idx_signedness: i.idx_signedness,
                check: i.check,
                len_source: i.len_source,
            },
            GepPlan::place(tmp_label, labels::LL_LV_IDX),
        ),
        HirExprKind::Deref(inner) => Ok(cg.lower_ptr(inner)?),
        _ => {
            let recv_val = cg.lower_expr(receiver)?;
            cg.as_ptr_or_spill(recv_val, tmp_label)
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
/// pointer unchanged and skip the cache machinery.
fn cached_heap_pointer_payload<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver_ty: &HirType,
    slot_ptr: Pointer<'ctx>,
    cache_key: HeapPtrSlot,
) -> Result<Pointer<'ctx>, CodegenError> {
    // Dynamic `T[]` and `ptr<T>` lower to an opaque pointer: the alloca holds
    // the buffer address, so load the slot once and GEP through the buffer, or
    // `local[i]` corrupts the pointer slot. `slot_holds_buffer_pointer` is shared
    // with `var_decl`'s cache seeding, so the two cannot drift.
    if !receiver_ty.slot_holds_buffer_pointer() {
        // Inline arrays / scalars: no load to elide, no cache entry
        // to maintain. Skip the cache machinery.
        return Ok(slot_ptr);
    }
    load_cached_heap_pointer(cg, slot_ptr, cache_key)
}

/// The element address of a nested `outer[i]`, as the bare pointer the
/// recursion is written in.
///
/// The element type the address carries is dropped deliberately: what this
/// recursion wants is *where* the sub-object sits, and the caller GEPs on from
/// there through the field or index below it. The type is re-established at the
/// access that finally reads or writes.
fn index_place_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    access: super::IndexAccess<'_>,
    plan: GepPlan<'_>,
) -> Result<Pointer<'ctx>, CodegenError> {
    Ok(compute_index_gep(cg, access, plan)?.ptr())
}

/// Read a `Direct` slot as a buffer pointer for the index path.
///
/// A `Local` / `Param` indexed in a `Direct` (in-register) slot is
/// expected to hold the backing-storage pointer (sema guarantees an
/// index receiver is pointer-like; an inline `T[N]` arrives as an
/// `ArrayValue` through the generic arm of [`receiver_base_ptr`]). A
/// raw `into_pointer_value()` would *panic* should a future pass place
/// a by-value aggregate in an indexable `Direct` slot; we instead
/// return the same typed error the generic non-indexable arm raises, so
/// the invariant break surfaces as a `CodegenError`, never a crash that
/// could unwind across the FFI boundary (CONV-021/023).
fn direct_slot_ptr<'ctx>(
    v: Value<'ctx>,
    receiver: &HirExpr,
) -> Result<Pointer<'ctx>, CodegenError> {
    v.as_pointer()
        .ok_or_else(|| internal_err(msg::index_receiver_not_indexable(&receiver.ty)))
}

/// Load the heap-buffer pointer held in `slot_ptr` once per block,
/// caching it under `cache_key`. A cache hit skips the reload — no
/// aliased store can reach the slot without going through `addr_of`
/// or a call, both of which clear the cache.
fn load_cached_heap_pointer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    slot_ptr: Pointer<'ctx>,
    cache_key: HeapPtrSlot,
) -> Result<Pointer<'ctx>, CodegenError> {
    if let Some(cached) = cg.cached_heap_ptr(cache_key) {
        return Ok(cached);
    }
    let ptr_ty = cg.pointer_type();
    let loaded = cg.ir().load(ptr_ty, slot_ptr, labels::LL_HEAP_PTR_LOAD)?;
    cg.record_heap_ptr(cache_key, loaded);
    Ok(loaded)
}
