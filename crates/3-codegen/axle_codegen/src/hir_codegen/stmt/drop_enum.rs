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
use axle_codegen_kernel::{expect_int, expect_ptr, TagSwitch, TagSwitchLabels};
use axle_hir::{ArrayElementCleanup, ElementOwnership, EnumPayloadDrop, HirType, LocalId, TypeId};
use inkwell::types::BasicTypeEnum;
use inkwell::AddressSpace;

// The teardown *shape* of a payload field is [`axle_hir::EnumPayloadDrop`],
// produced by `HirType::enum_payload_drop`. Codegen reads it; it does not
// classify. The cg-dependent details a shape leaves open (a `Shared`'s
// atomicity and last-drop destructor, a `T[]`'s per-element cleanup) are
// resolved at the emit site from the field `HirType` carried beside the shape.

/// One payload field that owns a resource.
struct OwningField<'hir> {
    /// Its index in the variant struct, for the GEP.
    index: u32,
    /// The teardown shape sema classified — see [`EnumPayloadDrop`].
    drop: EnumPayloadDrop,
    /// The declared field type, which the shape deliberately leaves the emit
    /// site to read: a `Shared`'s class, a `T[]`'s element type.
    ty: &'hir HirType,
}

/// One owning variant of an enum.
struct OwningVariant<'ctx, 'hir> {
    /// The tag value the active variant stored.
    discriminant: i64,
    /// The LLVM types of every payload field, for the variant-struct GEP.
    field_tys: Vec<BasicTypeEnum<'ctx>>,
    /// The fields with something to release. Never empty — a variant with none
    /// is not collected.
    owning: Vec<OwningField<'hir>>,
}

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

    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    // The blocks, the per-case branch to the continuation and the `switch`
    // itself are the kernel's: what is left here is what each case *does*.
    let mut switch = TagSwitch::open(
        &cg.ir(),
        tag,
        TagSwitchLabels {
            case: labels::LL_DROP_ENUM_CASE,
            cont: labels::LL_DROP_ENUM_CONT,
        },
    )?;

    for variant in &owning {
        // Invariant: the discriminant is non-negative and fits the tag width
        // (sema assigns enum discriminants in `[0, 2^width)` — the same
        // convention `aggregates::enum_ctor` writes the tag with and
        // `expr::match_enum` reads it with), so the case constant reproduces
        // the value the active variant stored. A negative or over-wide one
        // would desync the case from the stored tag and leak the variant's
        // owning fields — an upstream invariant breach, not a representable
        // enum here.
        let case_tag = cg
            .ir()
            .const_exact(tag_ty, i128::from(variant.discriminant))?;
        switch.arm(&cg.ir(), case_tag)?;

        let variant_st = cg.context.struct_type(&variant.field_tys, false);
        for field in &variant.owning {
            // Each owning field is a single pointer-shaped value in the union
            // slot (a `string`'s buffer pointer, an object / `Shared` / `Weak`
            // pointer, or a `T[]`'s user pointer); load it then route to its
            // teardown.
            let f_ptr = cg.ir().struct_gep(
                variant_st,
                storage_ptr,
                field.index,
                labels::LL_ENUM_FIELD_GEP,
            )?;
            let sv = expect_ptr(
                cg.ir().load(ptr_ty, f_ptr, labels::LL_ENUM_PAYLOAD_LOAD)?,
                "enum owning payload field loads as a pointer",
            )?;
            emit_field_teardown(cg, field, sv)?;
        }
    }

    // A tag naming no owning variant has nothing to release, so the default
    // is the continuation.
    let cont = switch.cont();
    switch.close(&cg.ir(), cont)?;
    Ok(())
}

/// Release one owning payload field, given the pointer already loaded out of
/// the union slot.
///
/// Exhaustive over [`EnumPayloadDrop`] with no wildcard, so a new teardown
/// shape breaks compilation here rather than silently freeing nothing.
fn emit_field_teardown<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    field: &OwningField<'_>,
    sv: inkwell::values::PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    match field.drop {
        // Unreachable: `collect_owning_variants` keeps only the fields whose
        // shape is an owning one.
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
        EnumPayloadDrop::Object(class) => emit_dtor_then_free(cg, Some(class), sv)?,
        EnumPayloadDrop::SharedDec => emit_shared_dec(cg, field.ty, sv)?,
        // A non-owning weak reference: release the weak count only, never a
        // strong dtor/free — a live strong owner still holds the payload.
        EnumPayloadDrop::WeakDec => emit_weak_dec_slot(cg, sv)?,
        EnumPayloadDrop::DynArray => emit_dyn_array_free(cg, field.ty, sv)?,
    }
    Ok(())
}

/// Strong drop of a co-owned `Shared<T>` payload: the `refcount_balance`
/// increment raised at the `EnumCtor` pairs with this decrement.
///
/// The class id — for atomicity and the last-drop destructor — is read off the
/// field type, this being a node-less site, so atomicity resolves through
/// `refcount_atomicity` exactly as the array-slot walk does.
///
/// The payload slot is guarded whatever the field type says: an enum living in
/// a zero-initialised class field (`ZeroInitPolicy::Required`) reads back tag 0
/// with a zero payload, so the first variant's `Shared<T>` is null and the type
/// denies it — the same reading the array walk applies to unwritten capacity.
fn emit_shared_dec<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    field_ty: &HirType,
    sv: inkwell::values::PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    let class = field_ty.peel_class_id();
    let atomicity = cg.refcount_atomicity(class);
    let dtor_class = class.filter(|c| read::class::destructor(cg, *c).is_some());
    emit_refcount_dec_with_drop(cg, sv, dtor_class, atomicity, PointerNullability::MaybeNull)
}

/// Walk a `T[]` payload exactly like a scope-exit `FreeArray`, from the array's
/// user pointer.
///
/// The variant owns its payload outright — constructing it moves the array in
/// and nothing else names the storage — so the objects are this teardown's to
/// release. The `string` face stays borrowed: an enum never carries the
/// instantiation stamp that makes a `string[]` element-owning.
fn emit_dyn_array_free<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    field_ty: &HirType,
    sv: inkwell::values::PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    let element_cleanup = match field_ty {
        HirType::Array { elem, .. } => ArrayElementCleanup::classify(
            elem,
            |c| read::class::destructor(cg, c).is_some(),
            ElementOwnership::owns_objects(),
        ),
        _ => ArrayElementCleanup::None,
    };
    lower_free_array_ptr(cg, sv, field_ty, &element_cleanup)
}

/// Every variant holding at least one owning field. A variant whose fields all
/// classify as [`EnumPayloadDrop::None`] is skipped.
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
        let owning: Vec<OwningField<'hir>> = v
            .fields
            .iter()
            .enumerate()
            .filter_map(|(i, t)| match t.enum_payload_drop() {
                EnumPayloadDrop::None => None,
                drop => Some(OwningField {
                    index: i as u32,
                    drop,
                    ty: t,
                }),
            })
            .collect();
        if owning.is_empty() {
            continue;
        }
        let field_tys = v
            .fields
            .iter()
            .map(|t| cg.mcg.type_mapper.map(t))
            .collect::<Result<Vec<_>, _>>()?;
        out.push(OwningVariant {
            discriminant: v.discriminant,
            field_tys,
            owning,
        });
    }
    Ok(out)
}
