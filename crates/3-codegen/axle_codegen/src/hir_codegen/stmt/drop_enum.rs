//! `HirStmtKind::DropEnumPayload` lowering — tag-keyed teardown of a
//! payload-bearing enum local's owning fields at scope exit.
//!
//! The enum value is an inline value-type union (`{ tag, storage }`), so
//! there is no allocation to free — only the owned resources a variant's
//! payload holds. Codegen loads the tag, `switch`es on the discriminant,
//! and in the matched variant's block releases each owning field read out
//! of the shared storage:
//!
//! * a `string` field — `axle_string_free`;
//! * an owning object pointer `HeapOwned<User>` — the class dtor-then-free;
//! * a `Shared<T>` reference — a strong `RefcountDec` (dtor + `axle_shared_free`
//!   on the last drop). The matching construct-time inc is raised by
//!   `hir_passes::refcount_balance` at the `EnumCtor` site, so the pair
//!   balances (the source keeps its own scope-exit dec — co-own, not a move);
//! * a `Weak<T>` reference — a null-safe `axle_weak_decrement`;
//! * a dynamic `T[]` buffer — the shared per-element walk + tier-correct free
//!   ([`lower_free_array_ptr`]), driven straight from the raw union pointer.
//!
//! Variants with no owning field fall through the `switch` default.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::array_free::{emit_dtor_then_free, lower_free_array_ptr};
use crate::hir_codegen::alloc::refcount::{emit_refcount_dec_with_drop, PointerNullability};
use crate::hir_codegen::alloc::transitions::emit_weak_dec_slot;
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::hir_codegen::runtime_call::{RuntimeCall, RuntimeReturn};
use crate::labels;
use axle_codegen_kernel::{expect_int, expect_ptr};
use axle_hir::{ArrayElementCleanup, HirType, HirTypeDef, LocalId, StringElemOwnership, TypeId};
use inkwell::types::BasicTypeEnum;
use inkwell::AddressSpace;

/// The scope-exit teardown shape for one resource-owning enum payload
/// field. Mirrors the resource set [`HirType::enum_payload_owns_resource`]
/// admits — the declaration gate and the drop-insertion collector key off
/// the same predicate, so this enum stays in lockstep with them. The
/// cg-dependent details (a `Shared`'s atomicity / destructor, a `T[]`'s
/// per-element cleanup) are resolved at the emit site from the field
/// [`HirType`] carried here, not baked in here.
enum FieldDrop {
    /// A `string` field — free its buffer with `axle_string_free`.
    StringFree,
    /// An owning object pointer (`HeapOwned<User>`) — run the class's
    /// destructor (when it has one) then `free` the allocation.
    Object(TypeId),
    /// A `Shared<T>` reference (`HeapShared`) — a strong `RefcountDec`;
    /// carries the field type so the emit site can read the class (dtor +
    /// atomicity) and the static nullability off it.
    Shared(HirType),
    /// A `Weak<T>` reference (`HeapWeak`) — a null-safe `axle_weak_decrement`.
    Weak,
    /// A dynamic `T[]` buffer — the shared per-element walk + tier-correct
    /// free; carries the array type for the element-cleanup classification
    /// and the buffer-tier free.
    DynArray(HirType),
}

/// One owning variant of an enum: its discriminant, the LLVM types of its
/// payload fields (for the variant-struct GEP), and, for each field that
/// owns a resource, its index paired with the teardown shape to emit.
type OwningVariant<'ctx> = (i64, Vec<BasicTypeEnum<'ctx>>, Vec<(u32, FieldDrop)>);

pub(in crate::hir_codegen) fn lower_drop_enum_payload(
    cg: &mut ProgramCodegen,
    local: LocalId,
    enum_ty: TypeId,
) -> Result<(), CodegenError> {
    // Variants carrying ≥1 owning field; nothing to do when every variant
    // is plain-old-data (the cleanup stmt should not have been inserted,
    // but tolerate it).
    let owning = collect_owning_variants(cg, enum_ty)?;
    if owning.is_empty() {
        return Ok(());
    }

    let slot_ptr = cg.resolve_local(local, ctx_hint::LOAD)?.as_alloca()?;
    let enum_st = cg
        .mcg
        .type_mapper
        .user_type(enum_ty.0)
        .ok_or_else(|| internal_err(msg::scoped_path_not_enum(enum_ty)))?;
    let BasicTypeEnum::IntType(tag_ty) = enum_st
        .get_field_type_at_index(0)
        .ok_or_else(|| internal_err(msg::enum_backing_not_int(enum_ty)))?
    else {
        return Err(internal_err(msg::enum_backing_not_int(enum_ty)));
    };

    // Tag + storage pointer, materialised in the current block (which the
    // switch will terminate). The storage pointer dominates every case.
    let tag_ptr = cg
        .ir()
        .struct_gep(enum_st, slot_ptr, 0, labels::LL_ENUM_TAG_GEP)?;
    let tag = expect_int(
        cg.ir().load(tag_ty, tag_ptr, labels::LL_ENUM_TAG)?,
        "enum discriminant tag loads as an integer",
    )?;
    let storage_ptr = cg
        .ir()
        .struct_gep(enum_st, slot_ptr, 1, labels::LL_ENUM_PAYLOAD_GEP)?;

    let entry_bb = cg
        .ir()
        .insert_block()
        .ok_or_else(|| internal_err(msg::DROP_ENUM_NO_BLOCK))?;
    let cur_fn = cg.current_function()?;
    let cont_bb = cg.ir().append_in(cur_fn, labels::LL_DROP_ENUM_CONT);
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());

    let mut cases = Vec::with_capacity(owning.len());
    for (disc, field_tys, owning_fields) in &owning {
        let case_bb = cg.ir().append_in(cur_fn, labels::LL_DROP_ENUM_CASE);
        cg.ir().position(case_bb);
        let variant_st = cg.context.struct_type(field_tys, false);
        for (fi, drop) in owning_fields {
            // Each owning field is a single pointer-shaped value in the union
            // slot (a `string`'s buffer pointer, an object / `Shared` / `Weak`
            // pointer, or a `T[]`'s user pointer); load it then route to its
            // teardown.
            let f_ptr =
                cg.ir()
                    .struct_gep(variant_st, storage_ptr, *fi, labels::LL_ENUM_FIELD_GEP)?;
            let sv = expect_ptr(
                cg.ir().load(ptr_ty, f_ptr, labels::LL_ENUM_PAYLOAD_LOAD)?,
                "enum owning payload field loads as a pointer",
            )?;
            match drop {
                FieldDrop::StringFree => {
                    RuntimeCall::new(
                        cg,
                        axle_common::abi::symbol::STRING_FREE,
                        RuntimeReturn::Void,
                    )
                    .arg_ptr(sv)
                    .build(labels::LL_FFI_STR_FREE_CALL)?;
                }
                FieldDrop::Object(class) => {
                    emit_dtor_then_free(cg, Some(*class), sv)?;
                }
                FieldDrop::Shared(field_ty) => {
                    // Strong drop of the co-owned `Shared<T>` payload: the
                    // `refcount_balance` inc raised at the `EnumCtor` pairs with
                    // this dec. The class id (for atomicity + the last-drop dtor)
                    // and the static nullability are read off the field type —
                    // this is a node-less site, so atomicity resolves through
                    // `refcount_atomicity` exactly like the array-slot walk.
                    let class = field_ty.peel_class_id();
                    let atomicity = cg.refcount_atomicity(class);
                    let dtor_class = class.filter(|c| cg.indices.destructors.contains_key(c));
                    emit_refcount_dec_with_drop(
                        cg,
                        sv,
                        dtor_class,
                        atomicity,
                        PointerNullability::of(field_ty),
                    )?;
                }
                FieldDrop::Weak => {
                    // A non-owning weak reference: release the weak count only,
                    // never a strong dtor/free (a live strong owner still holds
                    // the payload).
                    emit_weak_dec_slot(cg, sv)?;
                }
                FieldDrop::DynArray(arr_ty) => {
                    // The payload is the array's user pointer; walk it exactly
                    // like a scope-exit `FreeArray`, classifying the element
                    // cleanup from the declared element type (a `Borrowed`
                    // string gate — an enum never stamps element-owning
                    // `string[]`).
                    let element_cleanup = if let HirType::Array { elem, .. } = arr_ty {
                        ArrayElementCleanup::classify(
                            elem,
                            |c| cg.indices.destructors.contains_key(&c),
                            StringElemOwnership::Borrowed,
                        )
                    } else {
                        ArrayElementCleanup::None
                    };
                    lower_free_array_ptr(cg, sv, arr_ty, &element_cleanup)?;
                }
            }
        }
        cg.ir().br(cont_bb)?;
        // Invariant: the discriminant is non-negative and fits the tag
        // width (sema assigns enum discriminants in `[0, 2^width)` — the
        // same convention the construction side, `aggregates::enum_ctor`,
        // and the match side, `expr::match_enum`, write/read the tag
        // with). `sign_extend = false` therefore reproduces the exact
        // tag value the active variant stored; a switch case keyed on it
        // matches the stored tag and the variant's owning fields are
        // freed. A negative or over-wide discriminant would desync the
        // case from the stored tag and leak the variant's `string`
        // fields — but that is an upstream invariant breach, not a
        // representable enum here.
        cases.push((tag_ty.const_int(*disc as u64, false), case_bb));
    }

    cg.ir().position(entry_bb);
    cg.ir().switch(tag, cont_bb, &cases)?;
    cg.ir().position(cont_bb);
    Ok(())
}

/// Variants holding ≥1 owning field: `(discriminant, field LLVM types,
/// [(owning-field index, teardown shape)])`. The owning fields are `string`,
/// owning object pointers (`HeapOwned<User>`), `Shared<T>` / `Weak<T>`
/// references, and dynamic `T[]` buffers (per [`field_drop`]); a variant with
/// none is skipped.
fn collect_owning_variants<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    enum_ty: TypeId,
) -> Result<Vec<OwningVariant<'ctx>>, CodegenError> {
    let HirTypeDef::Enum { variants, .. } = cg.hir.type_def(enum_ty) else {
        return Err(internal_err(msg::scoped_path_not_enum(enum_ty)));
    };
    let mut out = Vec::new();
    for v in variants {
        let owning_fields: Vec<(u32, FieldDrop)> = v
            .fields
            .iter()
            .enumerate()
            .filter_map(|(i, t)| field_drop(t).map(|d| (i as u32, d)))
            .collect();
        if owning_fields.is_empty() {
            continue;
        }
        let field_tys = v
            .fields
            .iter()
            .map(|t| cg.mcg.type_mapper.map(t))
            .collect::<Result<Vec<_>, _>>()?;
        out.push((v.discriminant, field_tys, owning_fields));
    }
    Ok(out)
}

/// The teardown shape for a payload field type: returns `Some(_)` exactly
/// when `ty.enum_payload_owns_resource()` is `true` (it also extracts the
/// class `TypeId` / carries the field type, which the bare predicate
/// cannot). See [`FieldDrop`] for the lockstep rationale.
fn field_drop(ty: &HirType) -> Option<FieldDrop> {
    if matches!(ty, HirType::String) {
        return Some(FieldDrop::StringFree);
    }
    if let HirType::HeapOwned(inner) = ty {
        if let HirType::User(id) = inner.as_ref() {
            return Some(FieldDrop::Object(*id));
        }
    }
    if matches!(ty, HirType::HeapShared(_)) {
        return Some(FieldDrop::Shared(ty.clone()));
    }
    if matches!(ty, HirType::HeapWeak(_)) {
        return Some(FieldDrop::Weak);
    }
    if ty.is_dynamic_array() {
        return Some(FieldDrop::DynArray(ty.clone()));
    }
    // Structural lockstep: if `enum_payload_owns_resource` gains an owning
    // arm without a matching `FieldDrop` here, a `DropEnumPayload` would free
    // nothing — a silent leak. The assert fires in debug builds first.
    debug_assert!(
        !ty.enum_payload_owns_resource(),
        "field_drop returned None but enum_payload_owns_resource is true; \
         add a FieldDrop arm for {ty:?}"
    );
    None
}
