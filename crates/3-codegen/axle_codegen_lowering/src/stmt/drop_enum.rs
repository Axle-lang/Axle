//! `HirStmtKind::DropEnumPayload` lowering: tag-keyed teardown of the payload an
//! enum value owns.
//!
//! The value is an inline union (`{ tag, storage }`), so there is nothing to free
//! but what the active variant holds. Sema stamps which fields those are and how
//! each is released ([`EnumTeardown`]); this file loads the tag, switches on it
//! and transcribes the shapes.
//!
//! ```text
//!   tag ──► switch ──► variant 1 ──► field: load, null? ──► its ReleaseShape ─┐
//!                 ├──► variant 4 ──► field: …                                ├─► cont
//!                 └──► any other: nothing owed ──────────────────────────────┘
//! ```
//!
//! Every release sits behind a null test. A slot a `match` arm moved the payload
//! out of is cleared when that arm starts, while the tag still names the variant:
//! only the pointer says whether the payload is still here.
//!
//! [`EnumTeardown`]: axle_hir::program::EnumTeardown

use axle_common::abi::symbol;
use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ReleaseShape;

use axle_hir::program::{HirEnumVariant, VariantTeardown};
use axle_hir::stmt::ReleasedStorage;

use axle_codegen_llvm_kernel::ir::Pointer;
use axle_codegen_llvm_kernel::regions::{NullGuard, NullGuardLabels, TagSwitch, TagSwitchLabels};
use axle_codegen_llvm_kernel::types::{Packing, Repr};

use super::ProgramCodegen;
use crate::alloc::array_free::{emit_dtor_then_free, lower_free_array_ptr, FreeDoor};
use crate::alloc::refcount::{emit_refcount_dec_with_drop, PointerNullability};
use crate::alloc::transitions::emit_weak_dec_slot;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::read;
use crate::runtime_call::RuntimeCall;

/// One payload field the enum releases.
struct OwnedPayload<'hir> {
    /// Its index in the variant struct, for the GEP.
    index: FieldIndex,
    /// How sema says it is released.
    shape: &'hir ReleaseShape,
    /// The declared field type, which the walk of a `T[]` reads its slots by.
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
    /// owning fields; sema admits only what `HirType::admits_integer` accepts.
    discriminant: i128,
    /// The LLVM types of every payload field, for the variant-struct GEP.
    field_tys: Vec<Repr<'ctx>>,
    /// The fields it releases; never empty.
    owned: Vec<OwnedPayload<'hir>>,
}

impl<'ctx, 'hir> OwningVariant<'ctx, 'hir> {
    /// Pairs a variant's stamped `teardown` with the field types it is `declared`
    /// with, or `None` when the stamp names a field the variant does not have.
    fn of(
        cg: &ProgramCodegen<'ctx, 'hir>,
        declared: &'hir HirEnumVariant,
        teardown: &'hir VariantTeardown,
    ) -> Result<Option<Self>, CodegenError> {
        let owned: Option<Vec<OwnedPayload<'hir>>> = teardown
            .payloads
            .iter()
            .map(|payload| {
                Some(OwnedPayload {
                    index: payload.field,
                    shape: &payload.shape,
                    ty: declared.fields.get(payload.field.index())?,
                })
            })
            .collect();
        let field_tys = declared
            .fields
            .iter()
            .map(|ty| cg.mcg.type_mapper.map(ty))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(owned.map(|owned| OwningVariant {
            discriminant: declared.discriminant,
            field_tys,
            owned,
        }))
    }
}

/// Lowers `DropEnumPayload` over `storage`: a `switch` on its tag that releases
/// what the matched variant owns.
pub(crate) fn lower_drop_enum_payload(
    cg: &mut ProgramCodegen,
    storage: ReleasedStorage,
    enum_ty: TypeId,
) -> Result<(), CodegenError> {
    let owning = owning_variants(cg, enum_ty)?;

    let slot_ptr = cg.released_storage(storage)?.ptr();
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
        let case_tag = cg.ir().const_exact(tag_ty, variant.discriminant)?;
        switch.arm(&cg.ir(), case_tag)?;

        let variant_st = cg.types().struct_of(&variant.field_tys, Packing::Padded);
        for payload in &variant.owned {
            // Every payload an enum releases is one pointer in the union slot (a `string`
            // buffer, an object / `Shared` / `Weak`, or a `T[]` user pointer).
            let f_ptr = cg.declared_field_addr(
                variant_st,
                storage_ptr.ptr(),
                payload.index,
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
            emit_payload_release(cg, payload, sv)?;
            guard.close(&cg.ir())?;
        }
    }

    // A tag naming no owning variant has nothing to release, so the default
    // is the continuation.
    let cont = switch.cont();
    switch.close(&cg.ir(), cont)?;
    Ok(())
}

/// Transcribes the release of one payload field, from the pointer loaded out of
/// the union slot.
fn emit_payload_release<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    payload: &OwnedPayload<'_>,
    sv: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    match payload.shape {
        ReleaseShape::String => {
            RuntimeCall::new(cg, symbol::STRING_FREE)
                .arg(sv)
                .build(labels::LL_FFI_STR_FREE_CALL)?;
            Ok(())
        }
        ReleaseShape::Object(class) => emit_dtor_then_free(cg, *class, sv, FreeDoor::Frame),
        ReleaseShape::Shared(class) => emit_shared_dec(cg, *class, sv),
        // Releases the weak count only: a live strong owner still holds the payload.
        ReleaseShape::Weak => emit_weak_dec_slot(cg, sv),
        ReleaseShape::Array(slots) => lower_free_array_ptr(cg, sv, payload.ty, slots),
        ReleaseShape::Value(_) | ReleaseShape::Enum(_) | ReleaseShape::Slots(_) => {
            Err(internal_err(msg::ENUM_PAYLOAD_NOT_A_POINTER))
        }
    }
}

/// Strong drop of a co-owned `Shared<T>` payload, pairing with the
/// `refcount_balance` increment raised at the `EnumCtor`.
///
/// The caller tested `sv` against null, as it does for every payload: an enum in a class
/// field the pre-constructor `memset` zeroed reads back tag 0 with a null payload.
fn emit_shared_dec<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    class: Option<TypeId>,
    sv: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    let atomicity = cg.refcount_atomicity(class);
    emit_refcount_dec_with_drop(cg, sv, class, atomicity, PointerNullability::NonNull)
}

/// The variants of `enum_ty` that release something, as sema stamped them.
fn owning_variants<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    enum_ty: TypeId,
) -> Result<Vec<OwningVariant<'ctx, 'hir>>, CodegenError> {
    let unknown = || internal_err(msg::enum_teardown_unknown(enum_ty));
    let declared = read::layout::enum_variants(cg, enum_ty).ok_or_else(unknown)?;
    let teardown = read::layout::enum_teardown(cg, enum_ty).ok_or_else(unknown)?;

    teardown
        .variants
        .iter()
        .map(|owed| {
            let variant = declared.get(owed.variant.index()).ok_or_else(unknown)?;
            OwningVariant::of(cg, variant, owed)?.ok_or_else(unknown)
        })
        .collect()
}
