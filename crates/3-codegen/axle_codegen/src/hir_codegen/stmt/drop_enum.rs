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
use crate::hir_codegen::read;
use crate::hir_codegen::runtime_call::{RuntimeCall, RuntimeReturn};
use crate::labels;
use axle_codegen_kernel::{expect_int, expect_ptr};
use axle_hir::{ArrayElementCleanup, ElementOwnership, EnumPayloadDrop, HirType, LocalId, TypeId};
use inkwell::types::BasicTypeEnum;
use inkwell::AddressSpace;

// The teardown *shape* of a payload field is [`axle_hir::EnumPayloadDrop`],
// produced by `HirType::enum_payload_drop`. Codegen reads it; it does not
// classify. The cg-dependent details a shape leaves open (a `Shared`'s
// atomicity and last-drop destructor, a `T[]`'s per-element cleanup) are
// resolved at the emit site from the field `HirType` carried beside the shape.

/// One owning variant of an enum: its discriminant, the LLVM types of its
/// payload fields (for the variant-struct GEP), and, for each field that owns a
/// resource, its index paired with the sema-classified teardown shape and the
/// field type the shape leaves the emit site to read (a `Shared`'s class, a
/// `T[]`'s element type).
type OwningVariant<'ctx, 'hir> = (
    i64,
    Vec<BasicTypeEnum<'ctx>>,
    Vec<(u32, EnumPayloadDrop, &'hir HirType)>,
);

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

    let slot_ptr = cg.resolve_local(local, ctx_hint::LOAD)?.as_alloca()?.ptr();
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
        for (fi, drop, field_ty) in owning_fields {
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
                // Unreachable: `collect_owning_variants` keeps only the fields
                // whose shape is an owning one. Enumerated rather than
                // wildcarded so a new shape breaks here instead of silently
                // freeing nothing.
                EnumPayloadDrop::None => {}
                EnumPayloadDrop::StringFree => {
                    RuntimeCall::new(
                        cg,
                        axle_common::abi::symbol::STRING_FREE,
                        RuntimeReturn::Void,
                    )
                    .arg_ptr(sv)
                    .build(labels::LL_FFI_STR_FREE_CALL)?;
                }
                EnumPayloadDrop::Object(class) => {
                    emit_dtor_then_free(cg, Some(*class), sv)?;
                }
                EnumPayloadDrop::SharedDec => {
                    // Strong drop of the co-owned `Shared<T>` payload: the
                    // `refcount_balance` inc raised at the `EnumCtor` pairs with
                    // this dec. The class id (for atomicity + the last-drop
                    // dtor) is read off the field type — this is a node-less
                    // site, so atomicity resolves through `refcount_atomicity`
                    // exactly like the array-slot walk.
                    //
                    // The payload slot is guarded, whatever the field type says.
                    // An enum living in a zero-initialised class field
                    // (`ZeroInitPolicy::Required`) reads back tag 0 with a zero
                    // payload, so the first variant's `Shared<T>` is null and
                    // the type denies it — the same reading the array walk
                    // applies to unwritten capacity.
                    let class = field_ty.peel_class_id();
                    let atomicity = cg.refcount_atomicity(class);
                    let dtor_class = class.filter(|c| read::class::destructor(cg, *c).is_some());
                    emit_refcount_dec_with_drop(
                        cg,
                        sv,
                        dtor_class,
                        atomicity,
                        PointerNullability::MaybeNull,
                    )?;
                }
                EnumPayloadDrop::WeakDec => {
                    // A non-owning weak reference: release the weak count only,
                    // never a strong dtor/free (a live strong owner still holds
                    // the payload).
                    emit_weak_dec_slot(cg, sv)?;
                }
                EnumPayloadDrop::DynArray => {
                    // The payload is the array's user pointer; walk it exactly
                    // like a scope-exit `FreeArray`, classifying the element
                    // cleanup from the declared element type. The variant owns
                    // its payload outright — constructing it moves the array
                    // in and nothing else names the storage — so the objects
                    // are this teardown's to release. The `string` face stays
                    // borrowed: an enum never carries the instantiation stamp
                    // that makes a `string[]` element-owning.
                    let element_cleanup = if let HirType::Array { elem, .. } = field_ty {
                        ArrayElementCleanup::classify(
                            elem,
                            |c| read::class::destructor(cg, c).is_some(),
                            ElementOwnership::owns_objects(),
                        )
                    } else {
                        ArrayElementCleanup::None
                    };
                    lower_free_array_ptr(cg, sv, field_ty, &element_cleanup)?;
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
        cases.push((cg.ir().const_exact(tag_ty, i128::from(*disc))?, case_bb));
    }

    cg.ir().position(entry_bb);
    cg.ir().switch(tag, cont_bb, &cases)?;
    cg.ir().position(cont_bb);
    Ok(())
}

/// Variants holding ≥1 owning field: `(discriminant, field LLVM types,
/// [(owning-field index, teardown shape, field type)])`. A variant whose every
/// field classifies as [`EnumPayloadDrop::None`] is skipped.
///
/// The classification is `HirType::enum_payload_drop`'s, not this module's.
/// That is the whole point: the declaration gate, the `drop_insertion`
/// collector and this collector previously agreed by convention — codegen
/// re-derived the partition with its own `if matches!` chain and a
/// `debug_assert!` asking a future reader to keep the two in step. A release
/// build asserts nothing, so a field classified as owning upstream but
/// unmatched here freed nothing: a silent leak. Reading one shape makes the
/// disagreement unrepresentable.
fn collect_owning_variants<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    enum_ty: TypeId,
) -> Result<Vec<OwningVariant<'ctx, 'hir>>, CodegenError> {
    let Some(variants) = read::layout::enum_variants(cg, enum_ty) else {
        return Err(internal_err(msg::scoped_path_not_enum(enum_ty)));
    };
    let mut out = Vec::new();
    for v in variants {
        let owning_fields: Vec<(u32, EnumPayloadDrop, &'hir HirType)> = v
            .fields
            .iter()
            .enumerate()
            .filter_map(|(i, t)| match t.enum_payload_drop() {
                EnumPayloadDrop::None => None,
                shape => Some((i as u32, shape, t)),
            })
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
