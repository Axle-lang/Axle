//! Enum-variant pattern matching — tag compare + inline-union payload
//! destructuring. Split out of `match_expr` so each file keeps one focus.
//!
//! The scrutinee enum value is `{ tag, storage }` (or a bare tag for a
//! payload-free enum); a variant arm compares the tag to the stamped
//! discriminant and, when the variant binds payload fields, reads each out
//! of the union storage into its local — the destructure mirror of
//! `aggregates::enum_ctor`'s construction.

use axle_hir::{LocalId, TypeId};

use axle_codegen_kernel::compare::IntCmp;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Cond, Value};
use axle_codegen_kernel::widths::SignFill;

use super::slot;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::aggregates::{self, VariantSelector};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Match an enum-variant pattern: normalise the scrutinee to its tag
/// (a variant literal is already the tag; a loaded enum value is the
/// `{ tag, … }` struct) and compare it to the stamped discriminant. The
/// constant is built in the tag's own integer type, so the backing width
/// is honoured without a separate lookup. When the variant carries payload
/// binders, each bound field is read out of the inline union into its local.
///
/// The tag constant is built with [`SignFill::Zeroed`] because
/// `discriminant as u64` is already the full two's-complement pattern of the
/// stamped value — the sign is in the bits, not in how they are widened. The
/// construction side writes the same number through `const_exact`
/// (`aggregates::enum_ctor`), which refuses a value the tag width cannot hold
/// rather than truncating it; the two doors differ because the writer is the
/// side that can still be wrong about the width, and the reader is comparing
/// against whatever the writer stored.
pub(super) fn match_enum_variant<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    scrutinee: Value<'ctx>,
    enum_ty: TypeId,
    variant: VariantSelector,
    binds: &[(u32, LocalId)],
    bindings: &mut Vec<(u32, Option<slot::LocalSlot<'ctx>>)>,
) -> Result<Cond<'ctx>, CodegenError> {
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
    if !binds.is_empty() {
        bind_enum_payload(cg, scrutinee, enum_ty, variant.index, binds, bindings)?;
    }
    Ok(matched)
}

/// Read a matched variant's payload fields out of the inline union and
/// materialise each into its bound local. The enum value is spilled to an
/// alloca so the union storage can be GEP'd; the storage pointer is then
/// reinterpreted as the variant's field struct (opaque pointers make the
/// reinterpret free). Mirrors `match_struct`'s field load + bind.
fn bind_enum_payload<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    scrutinee: Value<'ctx>,
    enum_ty: TypeId,
    variant_index: u32,
    binds: &[(u32, LocalId)],
    bindings: &mut Vec<(u32, Option<slot::LocalSlot<'ctx>>)>,
) -> Result<(), CodegenError> {
    let enum_st = cg
        .mcg
        .type_mapper
        .user_type(enum_ty.0)
        .ok_or_else(|| internal_err(msg::scoped_path_not_enum(enum_ty)))?;
    let slot = cg.entry_alloca_init(scrutinee.repr(), scrutinee, labels::LL_ENUM_SPILL)?;
    let storage_ptr = cg
        .ir()
        .struct_gep(enum_st, slot.ptr(), 1, labels::LL_ENUM_PAYLOAD_GEP)?;
    let (variant_st, field_tys) = aggregates::variant_payload_struct(cg, enum_ty, variant_index)?;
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
