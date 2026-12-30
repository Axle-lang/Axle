//! GEP base-pointer resolution for `arr[i]`: the pointer that addresses the
//! receiver's backing storage, with `Local` / `Param` heap-pointer receivers
//! routed through a per-block cache ([`cached_heap_pointer_payload`]) so repeated
//! indexes into one array in a block reuse a single loaded pointer.
//!
//! [`HirType::slot_holds_buffer_pointer`] gates the cached load: it names the
//! types whose binding slot holds the buffer's *address* rather than the buffer,
//! the only question the GEP base depends on.
//!
//! The place a receiver names is read through [`place::receiver_form`], the
//! variant unpacker of the reading surface; this file only emits the address
//! each form calls for.

use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Addr, Pointer, Value};

use super::{cached_struct_field_gep, compute_index_gep, GepLabels, GepPlan};
use crate::ctx::resolve::ctx_hint;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::read::place::{self, ReceiverForm};
use crate::{slot, HeapPtrSlot, ProgramCodegen};

/// The pointer addressing `receiver`'s backing storage. A `Local` / `Param`
/// reads its own slot from `cg.state.bindings`, so an `arr[i] = ...` lands on
/// the original rather than on a discarded rvalue spill.
///
/// Every other receiver is lowered and pointer-or-spilled, correct for a read
/// since the spill holds the same bytes. A write must go through
/// [`place_base_ptr`], which addresses the receiver's own storage.
pub(crate) fn receiver_base_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    tmp_label: &str,
) -> Result<Pointer<'ctx>, CodegenError> {
    match place::receiver_form(receiver) {
        // A heap-pointer type stores the pointer in its alloca, so load it before
        // GEPing; a `Direct` slot already IS the buffer pointer.
        ReceiverForm::Local(id) => {
            let s = cg.resolve_local(id, ctx_hint::INDEX_RECEIVER)?;
            match s {
                slot::LocalSlot::Alloca(a) => {
                    cached_heap_pointer_payload(cg, &receiver.ty, a.ptr(), HeapPtrSlot::Local(id))
                }
                slot::LocalSlot::Direct(v) => direct_slot_ptr(v, receiver),
            }
        }
        ReceiverForm::Param(id) => {
            let s = cg.resolve_param(id, ctx_hint::INDEX_RECEIVER)?;
            let alloca = match s {
                slot::ParamSlot::Direct(v) => return direct_slot_ptr(v, receiver),
                slot::ParamSlot::Alloca(a) => a.ptr(),
            };
            let key = HeapPtrSlot::Param(id);
            cached_heap_pointer_payload(cg, &receiver.ty, alloca, key)
        }
        ReceiverForm::Field(_)
        | ReceiverForm::Index(_)
        | ReceiverForm::TupleElement { .. }
        | ReceiverForm::Deref(_)
        | ReceiverForm::Computed => computed_base_ptr(cg, receiver, tmp_label),
    }
}

/// A receiver that is not a binding: lowered, then used as the pointer it
/// yields or spilled to a slot when it yields an aggregate.
fn computed_base_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    tmp_label: &str,
) -> Result<Pointer<'ctx>, CodegenError> {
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

/// The pointer addressing `receiver`'s backing storage for a **write** (a field
/// or element store, or an `&` outliving the expression), recursing through
/// addressable receivers so the write reaches the original slot. The read path
/// (`mem::field`) may spill a faithful copy; a write on a copy is dropped.
///
/// 1. A receiver whose slot holds a pointer to the storage (`HeapOwned`,
///    `HeapShared`, `Borrow`, a dynamic `T[]`, a `ptr<T>`) is loaded, and the
///    loaded pointer is the address. A `Local` / `Param` goes through
///    [`receiver_base_ptr`], which caches the load per block.
/// 2. Otherwise the storage is inline: `Field` recurses to the outer storage
///    then GEPs the field, `Index` takes the shared index GEP (honouring the
///    bounds policy) as a place, `TupleElement` GEPs into the tuple's storage,
///    `Deref` is the dereferenced pointer itself.
///
/// Any other receiver is pointer-or-spilled, correct for the genuine pointer
/// receivers (`self`, a heap-returning call, a global); sema rejects by-value
/// temporaries upstream (`cannot_mutate_temporary_field`).
///
/// `labels.spill` names the possible spill; `labels.index_gep` names an indexed
/// receiver's GEP, so a **read** routed here is labelled as a read, not as the
/// write's `lv.idx`.
pub(crate) fn place_base_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    labels: GepLabels<'_>,
) -> Result<Pointer<'ctx>, CodegenError> {
    // `receiver_base_ptr` loads the pointer *and* caches it per block, which the
    // generic lowering below would forgo.
    let form = place::receiver_form(receiver);
    if matches!(form, ReceiverForm::Local(_) | ReceiverForm::Param(_)) {
        return receiver_base_ptr(cg, receiver, labels.spill);
    }

    // Load the address so `outer.inner.x = …` lands on what the slot points at.
    // `slot_holds_buffer_pointer`, not `is_pointer_like`: a dynamic `T[]`
    // answers `false` to the latter but holds a pointer. It is a property of the
    // type, so it is asked above the shape match.
    if receiver.ty.slot_holds_buffer_pointer() {
        let recv_val = cg.lower_expr(receiver)?;
        return cg.as_ptr_or_spill(recv_val, labels.spill);
    }
    match form {
        // Settled above, before the slot test.
        ReceiverForm::Local(_) | ReceiverForm::Param(_) => {
            receiver_base_ptr(cg, receiver, labels.spill)
        }
        // An inline aggregate field is addressed inside its parent.
        ReceiverForm::Field(f) => {
            let st = cg.resolve_struct_type(f.origin)?;
            let base = place_base_ptr(cg, &f.receiver, labels)?;
            let idx = cg.phys_field_index(f.origin, f.index);
            Ok(cached_struct_field_gep(cg, st, base, idx, &labels::ll_field_gep(idx))?.ptr())
        }

        // `outer[i].f = …`: the inner index is a place too, or the write lands in
        // a copy of `outer[i]`. The address's element type is dropped; the final
        // access re-establishes it.
        ReceiverForm::Index(i) => {
            let access = super::IndexAccess {
                receiver: &i.receiver,
                idx: &i.idx,
                idx_signedness: i.idx_signedness,
                check: i.check.value,
                len_source: i.len_source,
            };
            let plan = GepPlan::place(labels.spill, labels.index_gep);
            Ok(compute_index_gep(cg, access, plan)?.ptr())
        }
        ReceiverForm::TupleElement { tuple, index } => {
            Ok(tuple_element_place(cg, tuple, index, labels)?.ptr())
        }
        ReceiverForm::Deref(inner) => Ok(cg.lower_ptr(inner)?),
        ReceiverForm::Computed => {
            let recv_val = cg.lower_expr(receiver)?;
            cg.as_ptr_or_spill(recv_val, labels.spill)
        }
    }
}

/// The address of element `index` inside the storage of `tuple`, so a write through it
/// reaches the tuple rather than a copy of its element.
pub(crate) fn tuple_element_place<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    tuple: &HirExpr,
    index: FieldIndex,
    labels: GepLabels<'_>,
) -> Result<Addr<'ctx>, CodegenError> {
    let repr = cg.mcg.type_mapper.map(&tuple.ty)?;
    let layout = downcast::expect_struct_type(repr, msg::TUPLE_LOWERS_TO_A_STRUCT)?;
    let storage = place_base_ptr(cg, tuple, labels)?;
    let label = labels::ll_tuple_field(index.index());
    cg.declared_field_addr(layout, storage, index, &label)
}

/// The heap-buffer pointer the index path GEPs into, cached per block for
/// `Local` / `Param` receivers.
///
/// For heap-pointer wrappers (`HeapOwned<T>`, `HeapShared<T>`, `Borrow<T>`,
/// `ArenaRef<T>`) the alloca at `slot_ptr` holds the pointer to the buffer, so
/// GEPing into the alloca would index the stack slot. The `load` is emitted once
/// per block: the entry goes on a store to the binding, on `addr_of`, and on a
/// call sema stamped `CallerBuffers::MayMove` — a call that moves no buffer
/// leaves the pointer where the slot still holds it.
///
/// Inline arrays and scalars keep the alloca pointer unchanged.
fn cached_heap_pointer_payload<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver_ty: &HirType,
    slot_ptr: Pointer<'ctx>,
    cache_key: HeapPtrSlot,
) -> Result<Pointer<'ctx>, CodegenError> {
    // `slot_holds_buffer_pointer` is shared with `var_decl`'s cache seeding, so
    // the two cannot drift.
    if !receiver_ty.slot_holds_buffer_pointer() {
        return Ok(slot_ptr);
    }
    load_cached_heap_pointer(cg, slot_ptr, cache_key)
}

/// A `Direct` slot read as the buffer pointer of an index receiver. Sema
/// guarantees a pointer-like receiver (an inline `T[N]` arrives through the
/// generic arm of [`receiver_base_ptr`]); a by-value aggregate is reported as a
/// [`CodegenError`] rather than a panic that could unwind across the FFI
/// boundary.
fn direct_slot_ptr<'ctx>(
    v: Value<'ctx>,
    receiver: &HirExpr,
) -> Result<Pointer<'ctx>, CodegenError> {
    v.as_pointer()
        .ok_or_else(|| internal_err(msg::index_receiver_not_indexable(&receiver.ty)))
}

/// Loads the heap-buffer pointer held in `slot_ptr` once per block, cached under
/// `cache_key`; see [`cached_heap_pointer_payload`] for what drops the entry.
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

#[cfg(test)]
#[path = "receiver_tests.rs"]
mod tests;
