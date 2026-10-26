//! Enum-variant pattern matching: tag compare and inline-union payload
//! destructuring.
//!
//! The scrutinee enum value is `{ tag, storage }` (or a bare tag for a
//! payload-free enum); a variant arm compares the tag to the stamped
//! discriminant and, when the variant binds payload fields, reads each out of
//! the union storage into its local, the mirror of `aggregates::enum_ctor`.

use axle_hir::{LocalId, TypeId};

use axle_codegen_kernel::compare::IntCmp;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Cond, Value};
use axle_codegen_kernel::widths::SignFill;

use super::slot;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::aggregates::{self, VariantPayload, VariantSelector};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// An enum-variant pattern and the scope its payload binders join.
pub(super) struct EnumVariantArm<'a, 'ctx> {
    /// The enum the pattern names.
    pub enum_ty: TypeId,
    /// The variant's position and stamped discriminant.
    pub variant: VariantSelector,
    /// Payload field index and the local each one binds.
    pub payload: &'a [(u32, LocalId)],
    /// The arm's binding records, drained when the arm exits.
    pub bindings: &'a mut Vec<(u32, Option<slot::LocalSlot<'ctx>>)>,
}

/// Matches an enum-variant pattern: the scrutinee is normalised to its tag (a
/// variant literal is the tag, a loaded enum value the `{ tag, … }` struct) and
/// compared to the stamped discriminant in the tag's own integer type. Payload
/// binders are read out of the inline union into their locals.
///
/// The tag constant uses [`SignFill::Zeroed`] because `discriminant as u64` is
/// already the full two's-complement pattern. The writer (`aggregates::enum_ctor`)
/// uses `const_exact`, which refuses a value the tag width cannot hold; the
/// reader compares against whatever was stored.
pub(super) fn match_enum_variant<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    scrutinee: Value<'ctx>,
    arm: EnumVariantArm<'_, 'ctx>,
) -> Result<Cond<'ctx>, CodegenError> {
    let EnumVariantArm {
        variant, payload, ..
    } = arm;
    let tag = downcast::expect_int(
        aggregates::unwrap_enum_tag(cg, scrutinee)?,
        "enum scrutinee tag is an integer",
    )?;
    let disc = cg
        .ir()
        .const_bits(tag.repr(), variant.discriminant as u64, SignFill::Zeroed);
    let matched = cg
        .ir()
        .int_compare(IntCmp::Eq, tag, disc, labels::LL_MATCH_EQ)?;
    if !payload.is_empty() {
        bind_enum_payload(cg, scrutinee, arm)?;
    }
    Ok(matched)
}

/// Reads a matched variant's payload fields out of the inline union into their
/// bound locals. The enum value is spilled to an alloca so the union storage can
/// be GEP'd, and the storage pointer is reinterpreted as the variant's field
/// struct (free under opaque pointers), as `match_struct` does for fields.
fn bind_enum_payload<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    scrutinee: Value<'ctx>,
    arm: EnumVariantArm<'_, 'ctx>,
) -> Result<(), CodegenError> {
    let EnumVariantArm {
        enum_ty,
        variant,
        payload: binds,
        bindings,
    } = arm;
    let variant_index = variant.index;
    let enum_st = cg
        .mcg
        .type_mapper
        .user_type(enum_ty)
        .ok_or_else(|| internal_err(msg::scoped_path_not_enum(enum_ty)))?;
    let slot = cg.entry_alloca_init(scrutinee.repr(), scrutinee, labels::LL_ENUM_SPILL)?;
    let storage_ptr = cg
        .ir()
        .struct_gep(enum_st, slot.ptr(), 1, labels::LL_ENUM_PAYLOAD_GEP)?;
    let VariantPayload {
        layout: variant_st,
        field_types: field_tys,
    } = aggregates::variant_payload_struct(cg, enum_ty, variant_index)?;
    for (field_index, local_id) in binds {
        let f_ty = *field_tys.get(*field_index as usize).ok_or_else(|| {
            internal_err(msg::enum_payload_field_index_oor(enum_ty, *field_index))
        })?;
        let f_ptr = cg.ir().struct_gep(
            variant_st,
            storage_ptr.ptr(),
            *field_index,
            labels::LL_ENUM_FIELD_GEP,
        )?;
        let val = cg.ir().load_at(f_ptr, labels::LL_ENUM_PAYLOAD_LOAD)?;
        let alloca = cg.entry_alloca_init(f_ty, val, labels::LL_MATCH_BIND)?;
        let prev = cg
            .state
            .bindings
            .locals
            .insert(local_id.0, slot::LocalSlot::Alloca(alloca));
        bindings.push((local_id.0, prev));
    }
    Ok(())
}
