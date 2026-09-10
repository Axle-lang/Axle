//! Layout glue: read codegen's authoritative struct layout to build a
//! path-aware field access [`FieldTbaaPlan`].
//!
//! `cg` is threaded context, the `TypeId` / field index the subject — a
//! free function per CONV-011. Reads only the type's registered layout
//! (field types + `TargetData` offsets), never an HIR expression shape,
//! so the offsets it stamps are the same ones the field GEPs use.

use inkwell::types::StructType;

use axle_hir::AliasClass;
use axle_hir::{HirTypeDef, TypeId};

use super::class::FieldDesc;
use super::tree::FieldTbaaPlan;
use crate::hir_codegen::{read, ProgramCodegen};

/// Physical field descriptors for `origin`'s struct layout, or `None`
/// when the type cannot be described as a flat list of single-slot
/// scalar/pointer fields (an inline-aggregate field, or a slot count
/// that does not match the expected `header + fields (+ trailing tag)`
/// layout — a mismatch means a layout surprise we refuse to guess at).
///
/// Offsets come from the same [`AbiLayout`](axle_codegen_kernel::support::AbiLayout)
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
        // A value struct has no field inheritance — always path-eligible.
        HirTypeDef::Struct { fields, .. } => fields,
        // A class / exception participating in inheritance carries its base's
        // fields FLATTENED into its own field list, so a base and a subclass
        // describe the SAME physical field (same offset) under two DIFFERENT
        // struct nodes. LLVM's struct-path alias analysis climbs the base DAG
        // for the other tag's node and, finding only a flat scalar leaf (the
        // base is not nested as a subobject node), proves the two NoAlias —
        // a base-vs-derived-view miscompile of the same byte, invisible to
        // `module.verify()`. Path-aware TBAA is therefore sound only for an
        // inheritance-free class; any class with a base, or that is itself a
        // base of another, falls back to the flat scheme (which correctly
        // may-aliases the shared field).
        HirTypeDef::Class { fields, base, .. } | HirTypeDef::Exception { fields, base, .. } => {
            if base.is_some() || is_base_of_another(cg, origin) {
                return None;
            }
            fields
        }
        // Enums / aliases / traits are not accessed as `obj.field` with
        // this origin; opt them out of path-aware TBAA.
        _ => return None,
    };
    // The number of leading header slots (1 for a normal class's
    // `__type_id`, 0 otherwise), read as a fact so the offset is never
    // hard-coded — and never re-derived from `phys_field_index(origin, 0)`,
    // which stopped meaning this the moment sema could permute the fields.
    let header_slots = cg.class_header_slots(origin);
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
            AliasClass::I32
        } else {
            let logical = (phys - header_slots) as usize;
            user_fields.get(logical)?.ty.single_slot_alias_class()?
        };
        descs.push(FieldDesc { leaf, offset });
    }
    Some(descs)
}

/// `true` when some other class / exception extends `origin` — i.e.
/// `origin` is a base whose fields are flattened into a subclass. Such a
/// type shares physical field offsets with its subclasses under distinct
/// struct nodes, so it must not carry a path-aware TBAA node (see
/// [`physical_field_descs`]). A linear scan of the (small) type table;
/// path-aware TBAA is a codegen-time cost, not a hot path.
fn is_base_of_another(cg: &ProgramCodegen<'_, '_>, origin: TypeId) -> bool {
    read::class::has_subclass(cg, origin)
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
    // The node's identity is the type's declaring module plus its declared
    // **name**, never its `TypeId`: ids are minted per compilation and this
    // metadata outlives one — see `labels::ll_tbaa_struct_node`. A type with no
    // name has no identity that survives the merge, so it keeps the flat
    // scheme, and so does the second of two types that share one qualified name
    // (`TbaaTree` refuses it rather than declaring them equal).
    let type_name = read::class::qualified_name(cg, origin)?;
    let st = cg.resolve_struct_type(origin).ok()?;
    let fields = physical_field_descs(cg, origin, &st)?;
    let phys = cg.phys_field_index(origin, logical_index) as usize;
    let &FieldDesc {
        leaf: access,
        offset,
    } = fields.get(phys)?;
    Some(FieldTbaaPlan::new(type_name, fields, access, offset))
}
