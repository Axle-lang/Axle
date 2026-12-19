//! `obj.field` (eager) and `obj?.field` (null-guarded) lowering.
//!
//! Both shapes share the struct-GEP pattern; [`safe_field`] adds the null
//! guard. Read-only: writes through `Field` go through `assignment::lvalue`.
//!
//! [`field_read_base_ptr`] resolves the receiver's storage: a struct held
//! inline in an array (`arr[i].f`) is addressed where it sits, never loaded
//! whole and spilled to read one member; any other receiver is lowered and,
//! when only a value, spilled to a throwaway alloca.
//!
//! The write path resolves the real backing pointer through [`place_base_ptr`]
//! so the store lands in the owning storage, not a copy.

use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{FieldReceiverStorage, LoadAbiAttrs};

use axle_hir::expr::{HirExpr, HirFieldExpr};

use axle_codegen_llvm_kernel::ir::{Pointer, Value};
use axle_codegen_llvm_kernel::regions::{NullGuard, NullGuardLabels};

use super::{cached_struct_field_gep, place_base_ptr, GepLabels};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::optimization::tbaa::{self, AliasTag};
use crate::optimization::{dereferenceable_md, nonnull_md};
use crate::{nullable, read, ProgramCodegen};

/// Attaches `!dereferenceable(N)` to a loaded field pointer when sema stamped
/// an eligible pointee class on `load_attrs` (`hir_analyses::load_abi_attrs`).
///
/// `N` is read here off the authoritative `TargetData` layout, so it cannot be
/// over-stated. A class whose layout does not resolve gets no attribute: the
/// hint is not worth aborting emission.
fn attach_dereferenceable<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    loaded: Value<'ctx>,
    load_attrs: LoadAbiAttrs,
) -> Result<(), CodegenError> {
    let Some(pointee) = load_attrs.dereferenceable else {
        return Ok(());
    };
    let Ok(st) = cg.resolve_struct_type(pointee) else {
        return Ok(());
    };
    let n = cg.abi_layout().abi_size(st);
    dereferenceable_md::attach(cg.md(), loaded, n)?;
    Ok(())
}

/// The base pointer a field **read** takes off `receiver`, by the storage sema
/// stamped (`hir_analyses::field_receiver`).
///
/// A struct stored inline in an array (`arr[i].f`, `arr[i].inner.f`) is
/// addressed in the array's own storage through [`place_base_ptr`]; lowering it
/// as a value would load the whole element and spill it to read one member.
/// Every other receiver is lowered, then pointer-or-spilled.
///
/// The inline case borrows the write path's addressing but labels the index GEP
/// as a read's.
fn field_read_base_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    storage: FieldReceiverStorage,
    tmp_label: &str,
) -> Result<Pointer<'ctx>, CodegenError> {
    match storage {
        FieldReceiverStorage::InlineArrayElement => place_base_ptr(
            cg,
            receiver,
            GepLabels {
                spill: tmp_label,
                index_gep: labels::LL_INDEX_GEP,
            },
        ),
        FieldReceiverStorage::Value => {
            let value = cg.lower_expr(receiver)?;
            cg.as_ptr_or_spill(value, tmp_label)
        }
    }
}

/// `obj.field`: a GEP at `index` on `origin`'s struct layout, then a load. The
/// receiver is a value or pointer of a user type; `load_attrs` is sema's
/// attribute summary, read instead of inspecting `result_ty`.
pub(crate) fn field<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    access: &HirFieldExpr,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let &HirFieldExpr {
        ref receiver,
        index,
        origin,
        load_attrs,
        bytes,
        receiver_storage,
    } = access;
    let st = cg.resolve_struct_type(origin)?;

    // `(*p).f` addresses the bytes `p` names, so the access promises nothing
    // about their type or their alignment.
    let tag = AliasTag::of(bytes);
    let recv_ptr = field_read_base_ptr(cg, receiver, receiver_storage, labels::LL_RECV_TMP)?;

    // From the *logical* index: `field_tbaa_plan` shifts past the header itself.
    let field_tbaa = tbaa::field_tbaa_plan(cg, origin, index);
    let phys_index = cg.phys_field_index(origin, index);
    let addr = cached_struct_field_gep(
        cg,
        st,
        recv_ptr,
        phys_index,
        &labels::ll_field_gep(phys_index),
    )?;

    // A class value is its address and a sub-object's address is this GEP, so
    // there is nothing to load, annotate (an interior pointer is trivially
    // non-null and dereferenceable) or cache.
    if read::class::inlined_child(cg, origin, index).is_some() {
        return Ok(addr.ptr().into());
    }

    // A prior load through this CSE'd GEP stays valid until a store or call
    // invalidates the cache, as on the `arr[i]` path.
    if let Some(forwarded) = cg.cached_field_load(addr.ptr()) {
        return Ok(forwarded);
    }

    // The width comes from the address, off the struct layout.
    let loaded = cg.load_with(addr, result_ty, labels::LL_FIELD_LOAD, tag)?;

    // Non-null, dereferenceable and the field-path TBAA tag all assume the
    // address holds what its type says, which a raw-pointer access does not.
    if tag.states_the_bytes() {
        nonnull_md::attach_from_stamp(cg.md(), loaded, load_attrs)?;
        attach_dereferenceable(cg, loaded, load_attrs)?;

        // Present only where the parent is fully single-slot scalar fields;
        // otherwise the flat tag stands.
        if let Some(plan) = field_tbaa {
            cg.mcg.tbaa.attach_field_load(loaded, &plan)?;
        }
    }
    cg.seed_field_load(addr.ptr(), loaded);
    Ok(loaded)
}

/// `obj?.field`: a null receiver reaches the join with the result slot
/// zeroed, the non-null arm GEPs, loads and stores into it, and the join loads it.
///
/// The slot holds the *result*: the pointer itself for a pointer payload, the
/// tagged `{ i1 present, T }` pair for a value payload. The loaded field goes
/// through `nullable::lift_into_slot`, the one place that wrap is
/// written.
pub(crate) fn safe_field<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    access: &HirFieldExpr,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let &HirFieldExpr {
        ref receiver,
        index,
        origin,
        load_attrs,
        bytes,
        // A null-guarded receiver is a pointer, never an element held inline.
        receiver_storage: _,
    } = access;

    // The field's **declared** type, not a peel of `result_ty`: the peel cannot
    // tell `T` from an already-`T | null` field and would load an `i8` out of an
    // `{ i1, i8 }` slot.
    let inner_hir = read::class::field_type(cg, origin, index)
        .ok_or_else(|| internal_err(msg::safe_field_unknown_field(origin, index)))?;

    let st = cg.resolve_struct_type(origin)?;
    let tag = AliasTag::of(bytes);
    let recv_val = cg.lower_expr(receiver)?;
    let recv_ptr = recv_val
        .as_pointer()
        .ok_or_else(|| internal_err(msg::safe_field_receiver_not_pointer(recv_val.repr())))?;

    let result_llvm = cg.mcg.type_mapper.map(result_ty)?;
    let slot = cg.entry_slot(result_llvm, labels::LL_SAFE_SLOT)?;

    // The null path keeps this zero.
    let zero = cg.zero_of(result_llvm);
    cg.typed_store(slot, zero, result_ty)?;

    let guard = NullGuard::open(
        &cg.ir(),
        recv_ptr,
        NullGuardLabels {
            compare: labels::LL_SAFE_ISNULL,
            work: labels::LL_SAFE_LOAD,
            join: labels::LL_SAFE_MERGE,
        },
    )?;
    branch_weights::attach_flipped(cg.md(), guard.branch(), BranchProfile::NullCheck)?;

    let slot_index = cg.phys_field_index(origin, index);
    let addr = cached_struct_field_gep(
        cg,
        st,
        recv_ptr,
        slot_index,
        &labels::ll_field_gep(slot_index),
    )?;
    let loaded = cg.load_with(addr, inner_hir, labels::LL_FIELD_LOAD, tag)?;

    // As in `field`: the claims need the address to hold its type.
    if tag.states_the_bytes() {
        nonnull_md::attach_from_stamp(cg.md(), loaded, load_attrs)?;
        attach_dereferenceable(cg, loaded, load_attrs)?;
    }
    let present = nullable::lift_into_slot(cg, result_ty, inner_hir, loaded)?;
    cg.typed_store(slot, present, result_ty)?;
    guard.close(&cg.ir())?;

    let merged = cg.typed_load(slot, result_ty, labels::LL_SAFE_VAL)?;
    Ok(merged)
}

#[cfg(test)]
#[path = "field_tests.rs"]
mod tests;
