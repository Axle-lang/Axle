//! `obj.field` (eager) and `obj?.field` (null-guarded) lowering.
//!
//! Both shapes share the struct-GEP pattern; `safe_field` adds the null check
//! and the branchy load-into-slot dance its doc-comment describes. Read-only —
//! writes through `Field` go through `assignment::lvalue`.
//!
//! The receiver's storage is resolved by [`field_read_base_ptr`]:
//! a struct held inline in an array (`arr[i].f`) is addressed where it sits and
//! never loaded whole and spilled to read one member; every other receiver is
//! lowered and spilled to a throwaway alloca when it is only a value. The write
//! path resolves the real backing pointer through `place_base_ptr` so the store
//! lands in the owning storage, not a copy.

use axle_hir::{HirExpr, HirFieldExpr, HirType, LoadAbiAttrs};

use axle_codegen_kernel::ir::{Pointer, Value};
use axle_codegen_kernel::regions::{NullGuard, NullGuardLabels};

use super::{cached_struct_field_gep, place_base_ptr};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::hir_codegen::optimization::tbaa::{self, AliasTag};
use crate::hir_codegen::optimization::{dereferenceable_md, nonnull_md};
use crate::hir_codegen::{nullable, read, ProgramCodegen};
use crate::labels;

/// Attach `!dereferenceable(N)` to a freshly-loaded field pointer when
/// sema stamped an eligible pointee class on `load_attrs`. The class id
/// is the sema decision (`hir_analyses::load_abi_attrs`); the size `N`
/// is projected here off codegen's authoritative `TargetData` layout, so
/// the two never drift on an over-stated `N`. No-op when the class
/// layout can't be resolved (drift is caught elsewhere) — an
/// optimisation hint is never worth aborting emission.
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

/// The base pointer a field **read** takes off `receiver`.
///
/// A struct stored inline in an array (`arr[i].f`, `arr[i].inner.f`) is addressed
/// in the array's own storage through [`place_base_ptr`]: lowering it as a value
/// would load the whole element and spill it just to read one member out of the
/// copy. Every other receiver takes the read fallback — lower it, then
/// pointer-or-spill — because only an array or pointer receiver can be addressed
/// as an index place, and a class element is a pointer the value path loads.
///
/// The inline-element case takes the write path's resolver for the *addressing*
/// but names the nested index GEP for a read, so a read never reaches the IR
/// wearing the write's `lv.idx`.
fn field_read_base_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    tmp_label: &str,
) -> Result<Pointer<'ctx>, CodegenError> {
    if read::place::is_inline_struct_element(cg, receiver) {
        return place_base_ptr(cg, receiver, tmp_label, labels::LL_INDEX_GEP);
    }
    let value = cg.lower_expr(receiver)?;
    cg.as_ptr_or_spill(value, tmp_label)
}

/// `obj.field` — receiver must resolve to a value-or-pointer of a
/// user type. We GEP at the given field index on the struct layout
/// registered for `origin`, then load. `load_attrs` is the
/// sema-stamped LLVM attribute summary; codegen reads it instead
/// of inspecting `result_ty` shape.
pub(in crate::hir_codegen) fn field<'ctx, 'hir>(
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
    } = access;
    let st = cg.resolve_struct_type(origin)?;
    // `(*p).f` addresses the bytes `p` names, so the access promises nothing
    // about their type or their alignment.
    let tag = AliasTag::of(bytes);
    let recv_ptr = field_read_base_ptr(cg, receiver, labels::LL_RECV_TMP)?;
    // Build the path-aware TBAA plan from the *logical* index before it
    // is shifted to the physical slot — `field_tbaa_plan` does its own
    // header shift off the layout.
    let field_tbaa = tbaa::field_tbaa_plan(cg, origin, index);
    let phys_index = cg.phys_field_index(origin, index);
    let addr = cached_struct_field_gep(
        cg,
        st,
        recv_ptr,
        phys_index,
        &labels::ll_field_gep(phys_index),
    )?;
    // A child inside its parent has no pointer to load: a class value is its
    // address, and a sub-object's address is this GEP. No `!nonnull` /
    // `!dereferenceable` stamp goes with it (an interior pointer into a live
    // parent is trivially both), nor a load-cache entry (the GEP is already CSE'd).
    if read::class::inlined_child(cg, origin, index).is_some() {
        return Ok(addr.ptr().into());
    }
    // Forward a repeated `obj.field` read in the same block: the field GEP is
    // CSE'd, so a prior load through it stays valid until a store/call
    // invalidates the cache (mirrors the `arr[i]` store-forwarding path).
    if let Some(forwarded) = cg.cached_field_load(addr.ptr()) {
        return Ok(forwarded);
    }
    // The width is the field's, read off the struct layout by the address —
    // not `map(result_ty)` beside it. The two answered the same thing and
    // nothing held them to it.
    let loaded = cg.load_with(addr, result_ty, labels::LL_FIELD_LOAD, tag)?;
    // These claims — non-null, dereferenceable, and the field-path TBAA tag
    // refining `load_with`'s flat tag — all rest on one premise: that the
    // address holds what its type says. A raw-pointer access makes none of them.
    if tag.states_the_bytes() {
        nonnull_md::attach_from_stamp(cg.md(), loaded, load_attrs)?;
        attach_dereferenceable(cg, loaded, load_attrs)?;
        // The refinement only lands where the parent struct is fully
        // describable as single-slot scalar fields; otherwise the flat tag
        // stands.
        if let Some(plan) = field_tbaa {
            cg.mcg.tbaa.attach_field_load(loaded, &plan)?;
        }
    }
    cg.seed_field_load(addr.ptr(), loaded);
    Ok(loaded)
}

/// `obj?.field` — null-guarded field access. Lowering shape:
/// ```text
///    recv_ptr = lower(receiver)
///    is_null  = recv_ptr == null
///    slot     = alloca(NullableT)  // zero-initialised in entry
///    if is_null branch → safe.merge (leave slot at null)
///    else branch       → safe.load  (GEP + load + store into slot)
///    safe.merge        → load slot
/// ```
///
/// The guard is `kernel::NullGuard`, which owns the blocks-and-branch: a null
/// receiver reaches the join with the slot untouched, so the branch is the
/// whole of the null path and no block is emitted to hold it.
///
/// The slot holds the *result*, and a nullable takes two shapes: over a
/// pointer payload it is the pointer itself, over a value payload the tagged
/// `{ i1 present, T }` pair. The loaded field is put through
/// `nullable::coerce_nullable_boundary` before the store, which is the one
/// place that wrap is written and a no-op for the pointer shape.
pub(in crate::hir_codegen) fn safe_field<'ctx, 'hir>(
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
    } = access;
    // What the load reads is the field's **declared** type, asked of the
    // declaration rather than guessed by peeling `result_ty` — the peel cannot
    // tell `T` from an already-`T | null` `f` and would load an `i8` out of an
    // `{ i1, i8 }` slot. Its LLVM width is the address's, off the struct layout.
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
    // Null-initialise the slot so the null branch is a no-op.
    let zero = cg.zero_of(result_llvm);
    cg.typed_store(slot, zero, result_ty)?;

    // The guard is the kernel's: its null path goes straight to the join,
    // which is what the separate empty block here amounted to. The slot keeps
    // the zero it was initialised with, so a null receiver answers null.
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

    // Load branch — GEP into the struct layout, load the field at its declared
    // LLVM type, and store it into the slot.
    //
    // The slot holds the *result*, whose width differs by payload shape: a
    // pointer nullable is the pointer and the loaded value goes in as it stands;
    // a value nullable is `{ i1 present, T }`, so a bare `T` needs the
    // `coerce_nullable_boundary` wrap (a no-op for the pointer shape).

    let index = cg.phys_field_index(origin, index);
    let addr = cached_struct_field_gep(cg, st, recv_ptr, index, &labels::ll_field_gep(index))?;
    let loaded = cg.load_with(addr, inner_hir, labels::LL_FIELD_LOAD, tag)?;
    // See the sibling read: the two claims rest on the address holding what
    // its type says, which a raw pointer does not promise.
    if tag.states_the_bytes() {
        nonnull_md::attach_from_stamp(cg.md(), loaded, load_attrs)?;
        attach_dereferenceable(cg, loaded, load_attrs)?;
    }
    let present = nullable::coerce_nullable_boundary(cg, result_ty, loaded)?;
    cg.typed_store(slot, present, result_ty)?;
    guard.close(&cg.ir())?;

    // At the join, both paths have written the slot: the guarded one its
    // value, the null one the zero it was initialised with.
    let merged = cg.typed_load(slot, result_ty, labels::LL_SAFE_VAL)?;
    Ok(merged)
}
