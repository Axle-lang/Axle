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

use super::{cached_struct_field_gep, compute_index_gep, GepPlan};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::hir_codegen::{slot, HeapPtrSlot, ProgramCodegen};
use crate::labels;
use axle_codegen_kernel::expect_ptr;
use axle_hir::{HirExpr, HirType};
use inkwell::values::{BasicValueEnum, PointerValue};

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
            // A static inline `T[N]` param crosses the ABI as an opaque
            // pointer (see `HirTypeMapper::param_abi_type`), so its
            // alloca holds the pointer to the caller's buffer — load it
            // before GEPing, same shape as the pointer-like wrappers.
            // `cached_heap_pointer_payload` only loads for pointer-like
            // / dynamic-array receivers, so the static-array case is
            // handled here directly.
            if receiver.ty.is_static_array() {
                load_cached_heap_pointer(cg, alloca, key)
            } else {
                cached_heap_pointer_payload(cg, &receiver.ty, alloca, key)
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

/// Resolve the pointer addressing `receiver`'s backing storage for a **write**
/// — a field store, an element store, or an `&` whose address outlives the
/// expression — so the store lands on the real slot instead of a throwaway
/// spill. Resolves recursively, so a write through any addressable receiver
/// reaches its storage. Two questions, in order:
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
///
/// This is the write-side counterpart of the read path: `mem::field`
/// only needs a faithful *copy* to read from, so it can spill, but a
/// write must reach the original storage or the mutation is dropped.
pub(in crate::hir_codegen) fn place_base_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    tmp_label: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    use axle_hir::HirExprKind;
    // A `Local` / `Param` keeps its own resolution even when its type is
    // pointer-like: `receiver_base_ptr` loads the pointer *and* caches the load
    // per block, which the generic lowering below would forgo.
    if matches!(receiver.kind, HirExprKind::Local(_) | HirExprKind::Param(_)) {
        return receiver_base_ptr(cg, receiver, tmp_label);
    }
    // Anything else whose slot holds a **buffer pointer** — a `HeapOwned` /
    // `HeapShared` / `Borrow` object, a dynamic `T[]`, a `ptr<T>` — stores the
    // address of the storage, not the storage. Load it, exactly as the read path
    // does via `lower_expr`, so a write through `outer.inner.x = …` or
    // `boxes[i].slots[j] = …` lands on what the slot points at rather than
    // overwriting the pointer.
    //
    // [`HirType::slot_holds_buffer_pointer`] and not `is_pointer_like`: a
    // dynamic `T[]` answers `false` to the second and holds a pointer all the
    // same, so asking the narrower question addresses `self.data[i] = …` at the
    // field slot instead of at the buffer — the whole stdlib, silently.
    //
    // Asked above the shape match because it is a property of the receiver's
    // *type*, and every addressable shape below asks it the same way: leaving it
    // on the `Field` arm alone is what let an indexed element of pointers be
    // written as though it were the object.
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
            // Shift past the class `__type_id` header (no-op for structs).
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
    slot_ptr: PointerValue<'ctx>,
    cache_key: HeapPtrSlot,
) -> Result<PointerValue<'ctx>, CodegenError> {
    // Dynamic-sized arrays (`T[]`) and typed raw pointers (`ptr<T>`)
    // lower to an opaque pointer at the LLVM level — the local / param
    // alloca holds the buffer address, not the inline buffer. Treat
    // them the same as the pointer-like wrappers: load the slot once,
    // GEP through the loaded buffer. Without this, `local[i]` GEPs into
    // the alloca's pointer-storage slot instead of the heap buffer,
    // corrupting memory the moment a write hits an "index ≥ 1" cell.
    // Which types those are is `HirType::slot_holds_buffer_pointer`'s
    // answer, so this site and the load-cache seeding in
    // `stmt::var_decl` cannot drift apart.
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
) -> Result<PointerValue<'ctx>, CodegenError> {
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
    v: BasicValueEnum<'ctx>,
    receiver: &HirExpr,
) -> Result<PointerValue<'ctx>, CodegenError> {
    match v {
        BasicValueEnum::PointerValue(p) => Ok(p),
        _ => Err(internal_err(msg::index_receiver_not_indexable(
            &receiver.ty,
        ))),
    }
}

/// Load the heap-buffer pointer held in `slot_ptr` once per block,
/// caching it under `cache_key`. A cache hit skips the reload — no
/// aliased store can reach the slot without going through `addr_of`
/// or a call, both of which clear the cache.
fn load_cached_heap_pointer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    slot_ptr: PointerValue<'ctx>,
    cache_key: HeapPtrSlot,
) -> Result<PointerValue<'ctx>, CodegenError> {
    if let Some(cached) = cg.cached_heap_ptr(cache_key) {
        return Ok(cached);
    }
    let ptr_ty = cg.opaque_ptr_type();
    let loaded = expect_ptr(
        cg.ir().load(ptr_ty, slot_ptr, labels::LL_HEAP_PTR_LOAD)?,
        "heap-buffer slot loads as a pointer",
    )?;
    cg.record_heap_ptr(cache_key, loaded);
    Ok(loaded)
}
