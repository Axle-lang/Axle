//! Layout glue: read codegen's authoritative struct layout to build a
//! path-aware field access [`FieldTbaaPlan`].
//!
//! `cg` is threaded context, the `TypeId` / field index the subject — a
//! free function per CONV-011. Reads only the type's registered layout
//! (field types + `TargetData` offsets), never an HIR expression shape,
//! so the offsets it stamps are the same ones the field GEPs use.

use super::class::{field_leaf, FieldDesc, TbaaLeafKey};
use super::tree::FieldTbaaPlan;
use crate::hir_codegen::ProgramCodegen;
use axle_hir::{HirTypeDef, TypeId};
use inkwell::types::StructType;

/// Physical field descriptors for `origin`'s struct layout, or `None`
/// when the type cannot be described as a flat list of single-slot
/// scalar/pointer fields (an inline-aggregate field, or a slot count
/// that does not match the expected `header + fields (+ trailing tag)`
/// layout — a mismatch means a layout surprise we refuse to guess at).
///
/// Offsets come from the same [`AbiLayout`](axle_codegen_kernel::AbiLayout)
/// oracle the field GEPs use, so a descriptor can never claim a wrong
/// offset. The RTTI `__type_id` tag slot (leading for a normal class,
/// trailing for a throwable) is described as its real `i32`.
fn physical_field_descs(
    cg: &ProgramCodegen<'_, '_>,
    origin: TypeId,
    st: &StructType<'_>,
) -> Option<Vec<FieldDesc>> {
    let def = cg.type_def(origin)?;
    let user_fields = match def {
        HirTypeDef::Struct { fields, .. }
        | HirTypeDef::Class { fields, .. }
        | HirTypeDef::Exception { fields, .. } => fields,
        // Enums / aliases / traits are not accessed as `obj.field` with
        // this origin; opt them out of path-aware TBAA.
        _ => return None,
    };
    // `phys_field_index(origin, 0)` is the number of leading header
    // slots (1 for a normal class's `__type_id`, 0 otherwise) — reused
    // here so the header offset is never hard-coded.
    let header_slots = cg.phys_field_index(origin, 0);
    // A class def (Class / Exception) that carries no leading header is
    // a throwable: its `__type_id` tag trails the user fields.
    let is_class_def = matches!(def, HirTypeDef::Class { .. } | HirTypeDef::Exception { .. });
    let trailing_tag = is_class_def && header_slots == 0;
    let n = st.count_fields();
    // Guard: the LLVM slot count must match the layout we reconstruct.
    // A divergence (inheritance flattening, a hidden slot) would make
    // the physical→logical mapping below wrong, so skip rather than
    // mis-describe a field.
    let expected = header_slots + user_fields.len() as u32 + u32::from(trailing_tag);
    if n != expected {
        return None;
    }
    let layout = cg.abi_layout();
    let mut descs = Vec::with_capacity(n as usize);
    for phys in 0..n {
        let offset = layout.offset_of_element(st, phys)?;
        let is_header = header_slots > 0 && phys == 0;
        let is_trailing = trailing_tag && phys == n - 1;
        let leaf = if is_header || is_trailing {
            // The hidden `__type_id` RTTI tag is a real `i32` slot.
            TbaaLeafKey::I32
        } else {
            let logical = (phys - header_slots) as usize;
            field_leaf(&user_fields.get(logical)?.ty)?
        };
        descs.push(FieldDesc { leaf, offset });
    }
    Some(descs)
}

/// Build the path-aware `!tbaa` plan for `origin.field_{logical_index}`,
/// or `None` to keep the flat scheme (the enclosing struct is not fully
/// describable as single-slot fields, or the id / index is out of
/// range). The access leaf and offset are read back off the struct's
/// own physical descriptor at the field's slot, so the access tag is
/// always consistent with the struct node — never a leaf that disagrees
/// with the node's field at that offset.
pub(in crate::hir_codegen) fn field_tbaa_plan(
    cg: &ProgramCodegen<'_, '_>,
    origin: TypeId,
    logical_index: u32,
) -> Option<FieldTbaaPlan> {
    let st = cg.resolve_struct_type(origin).ok()?;
    let fields = physical_field_descs(cg, origin, &st)?;
    let phys = cg.phys_field_index(origin, logical_index) as usize;
    let &FieldDesc {
        leaf: access,
        offset,
    } = fields.get(phys)?;
    Some(FieldTbaaPlan::new(origin.0, fields, access, offset))
}
