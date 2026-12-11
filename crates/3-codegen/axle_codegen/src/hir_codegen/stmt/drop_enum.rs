//! `HirStmtKind::DropEnumPayload` lowering: tag-keyed teardown of a
//! payload-bearing enum local's owning fields at scope exit.
//!
//! The enum value is an inline value-type union (`{ tag, storage }`), so there
//! is no allocation to free, only the owned resources a variant's payload holds.
//! Codegen loads the tag, `switch`es on the discriminant, and in the matched
//! variant's block releases each owning field read out of the shared storage:
//!
//! * a `string` field: `axle_string_free`;
//! * an owning object pointer `HeapOwned<User>`: the class dtor-then-free;
//! * a `Shared<T>` reference: a strong `RefcountDec` (dtor + `axle_shared_free`
//!   on the last drop). `hir_passes::refcount_balance` raises the matching inc
//!   at the `EnumCtor` site, so the pair balances (the source keeps its own
//!   scope-exit dec: co-own, not a move);
//! * a `Weak<T>` reference: a null-safe `axle_weak_decrement`;
//! * a dynamic `T[]` buffer: the shared per-element walk and tier-correct free
//!   ([`lower_free_array_ptr`]), driven from the raw union pointer.
//!
//! Variants with no owning field fall through the `switch` default.
//!
//! Every field teardown sits behind a null test. A slot a `match` arm moved the
//! payload out of was cleared to null at that arm's entry, so the release has to
//! read the pointer rather than trust the tag: the variant is still the active
//! one, and the payload already belongs to the binder.

use axle_common::abi::symbol;
use axle_hir::ty::ElementClassFacts;
use axle_hir::{
    ArrayElementCleanup, ElementOwnership, EnumPayloadDrop, HirType, HirTypeDef, LocalId, TypeId,
};

use axle_codegen_llvm_kernel::ir::Pointer;
use axle_codegen_llvm_kernel::regions::{NullGuard, NullGuardLabels, TagSwitch, TagSwitchLabels};
use axle_codegen_llvm_kernel::types::{Packing, Repr};

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::array_free::{emit_dtor_then_free, lower_free_array_ptr, FreeDoor};
use crate::hir_codegen::alloc::refcount::{emit_refcount_dec_with_drop, PointerNullability};
use crate::hir_codegen::alloc::transitions::emit_weak_dec_slot;
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::hir_codegen::read;
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::labels;

/// One payload field that owns a resource.
///
/// Codegen reads the teardown shape ([`EnumPayloadDrop`]) and never classifies;
/// the details a shape leaves open (a `Shared`'s atomics, a `T[]`'s per-element
/// cleanup) resolve from the field type.
struct OwningField<'hir> {
    /// Its index in the variant struct, for the GEP.
    index: u32,
    /// The teardown shape classified by `HirType::enum_payload_drop`.
    drop: EnumPayloadDrop,
    /// The declared field type: a `Shared`'s class, a `T[]`'s element type.
    ty: &'hir HirType,
}

/// One owning variant of an enum.
struct OwningVariant<'ctx, 'hir> {
    /// The tag value the active variant stored.
    ///
    /// Bounded by the backing's own range, sign included: a signed `i32`
    /// backing reaches here carrying `-1` (`enum E as i32 { Red = -1 }`).
    ///
    /// The case constant goes through `const_exact` at the tag's width, the
    /// door `aggregates::enum_ctor` writes the tag with, and `expr::match_enum`
    /// compares the same backing-width bit pattern, so the two's-complement
    /// bits reproduce the stored tag.
    ///
    /// A value outside the range would desync the case and leak the variant's
    /// owning fields; sema admits only what `limits::fits` accepts.
    discriminant: i64,
    /// The LLVM types of every payload field, for the variant-struct GEP.
    field_tys: Vec<Repr<'ctx>>,
    /// The fields with something to release; never empty.
    owning: Vec<OwningField<'hir>>,
}

/// Lowers `DropEnumPayload` for `local`: a `switch` on its tag that releases
/// the owning fields of the matched variant. Emits nothing when no variant owns
/// a field.
pub(in crate::hir_codegen) fn lower_drop_enum_payload(
    cg: &mut ProgramCodegen,
    local: LocalId,
    enum_ty: TypeId,
) -> Result<(), CodegenError> {
    // Tolerated though sema inserts the statement only for an owning enum.
    let owning = collect_owning_variants(cg, enum_ty)?;
    if owning.is_empty() {
        return Ok(());
    }

    let slot_ptr = cg.resolve_local(local, ctx_hint::LOAD)?.as_alloca()?.ptr();
    let enum_st = cg
        .mcg
        .type_mapper
        .user_type(enum_ty)
        .ok_or_else(|| internal_err(msg::scoped_path_not_enum(enum_ty)))?;
    let tag_ty = enum_st
        .field(0)
        .and_then(Repr::as_int)
        .ok_or_else(|| internal_err(msg::enum_backing_not_int(enum_ty)))?;

    // Materialised in the current block so the storage pointer dominates every case.
    let tag_ptr = cg
        .ir()
        .struct_gep(enum_st, slot_ptr, 0, labels::LL_ENUM_TAG_GEP)?;
    let tag = cg.ir().load_int_at(tag_ptr, labels::LL_ENUM_TAG)?;
    let storage_ptr = cg
        .ir()
        .struct_gep(enum_st, slot_ptr, 1, labels::LL_ENUM_PAYLOAD_GEP)?;

    // The kernel owns the blocks, the case branches and the `switch`; this
    // function owns what each case does.
    let mut switch = TagSwitch::open(
        &cg.ir(),
        tag,
        TagSwitchLabels {
            case: labels::LL_DROP_ENUM_CASE,
            cont: labels::LL_DROP_ENUM_CONT,
        },
    )?;

    for variant in &owning {
        let case_tag = cg
            .ir()
            .const_exact(tag_ty, i128::from(variant.discriminant))?;
        switch.arm(&cg.ir(), case_tag)?;

        let variant_st = cg.types().struct_of(&variant.field_tys, Packing::Padded);
        for field in &variant.owning {
            // Every owning field is one pointer in the union slot (a `string`
            // buffer, an object / `Shared` / `Weak`, or a `T[]` user pointer).
            let f_ptr = cg.ir().struct_gep(
                variant_st,
                storage_ptr.ptr(),
                field.index,
                labels::LL_ENUM_FIELD_GEP,
            )?;
            let sv = cg.ir().load_ptr_at(f_ptr, labels::LL_ENUM_PAYLOAD_LOAD)?;

            // A slot a `match` binder took the payload out of was cleared to
            // null when that arm body started (`clear_moved_payload_slots`).
            // The tag still names this variant, so the teardown must read the
            // pointer before deciding there is anything to release.
            let guard = NullGuard::open(
                &cg.ir(),
                sv,
                NullGuardLabels {
                    compare: labels::LL_DROP_ENUM_IS_NULL,
                    work: labels::LL_DROP_ENUM_NONNULL_BB,
                    join: labels::LL_DROP_ENUM_FIELD_JOIN_BB,
                },
            )?;
            emit_field_teardown(cg, field, sv)?;
            guard.close(&cg.ir())?;
        }
    }

    // A tag naming no owning variant has nothing to release, so the default
    // is the continuation.
    let cont = switch.cont();
    switch.close(&cg.ir(), cont)?;
    Ok(())
}

/// Releases one owning payload field from the pointer loaded out of the union slot.
///
/// Exhaustive over [`EnumPayloadDrop`] with no wildcard, so a new teardown
/// shape breaks compilation here rather than silently freeing nothing.
fn emit_field_teardown<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    field: &OwningField<'_>,
    sv: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    match field.drop {
        // `collect_owning_variants` keeps only owning shapes.
        EnumPayloadDrop::None => {}
        EnumPayloadDrop::StringFree => {
            RuntimeCall::new(cg, symbol::STRING_FREE)
                .arg(sv)
                .build(labels::LL_FFI_STR_FREE_CALL)?;
        }
        EnumPayloadDrop::Object(class) => {
            emit_dtor_then_free(cg, Some(class), sv, FreeDoor::Frame)?
        }
        EnumPayloadDrop::SharedDec => emit_shared_dec(cg, field.ty, sv)?,
        // Releases the weak count only: a live strong owner still holds the payload.
        EnumPayloadDrop::WeakDec => emit_weak_dec_slot(cg, sv)?,
        EnumPayloadDrop::DynArray => emit_dyn_array_free(cg, field.ty, sv)?,
    }
    Ok(())
}

/// Strong drop of a co-owned `Shared<T>` payload, pairing with the
/// `refcount_balance` increment raised at the `EnumCtor`.
///
/// The class id is read off the field type, this being a node-less site, as the
/// array-slot walk does.
///
/// The slot is null-guarded whatever the type says: an enum in a class field
/// the pre-constructor `memset` zeroed reads back tag 0 with a null payload.
fn emit_shared_dec<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    field_ty: &HirType,
    sv: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    let class = field_ty.peel_class_id();
    let atomicity = cg.refcount_atomicity(class);
    let dtor_class = class.filter(|c| read::class::destructor(cg, *c).is_some());
    emit_refcount_dec_with_drop(cg, sv, dtor_class, atomicity, PointerNullability::MaybeNull)
}

/// Walks a `T[]` payload like a scope-exit `FreeArray`, from the array's user
/// pointer.
///
/// The variant owns its payload outright (constructing it moves the array in),
/// so the objects are this teardown's to release. A `string[]` stays borrowed:
/// an enum never carries the instantiation stamp that makes it element-owning.
fn emit_dyn_array_free<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    field_ty: &HirType,
    sv: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    let HirType::Array { elem, .. } = field_ty else {
        return Err(internal_err(msg::DYN_ARRAY_PAYLOAD_NOT_ARRAY));
    };
    let element_cleanup = ArrayElementCleanup::classify_with_facts(
        elem,
        ElementClassFacts {
            has_dtor: |c| read::class::destructor(cg, c).is_some(),
            is_trait: |c| matches!(cg.type_def(c), Some(HirTypeDef::Trait { .. })),
            is_heap_class: |c| read::class::is_heap_class(cg, c),
            is_struct_value: |c| matches!(cg.type_def(c), Some(HirTypeDef::Struct { .. })),
        },
        ElementOwnership::owns_objects(),
    );
    lower_free_array_ptr(cg, sv, field_ty, &element_cleanup)
}

/// Every variant holding at least one owning field; one whose fields all
/// classify as [`EnumPayloadDrop::None`] is skipped.
///
/// `HirType::enum_payload_drop` is also read by the declaration gate and the
/// `drop_insertion` collector, so the three cannot partition differently; a
/// field owning upstream but unmatched here would be a silent leak.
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
