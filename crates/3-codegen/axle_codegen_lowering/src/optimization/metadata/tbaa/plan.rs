//! Layout glue: read the registered struct layout (field types and
//! `TargetData` offsets, never an HIR expression shape) to build a path-aware
//! [`FieldTbaaPlan`] whose offsets are the ones the field GEPs use.

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::AliasClass;

use axle_hir::program::HirTypeDef;

use axle_codegen_llvm_kernel::types::StructRepr;

use super::class::FieldDesc;
use super::tree::FieldTbaaPlan;
use crate::{read, ProgramCodegen};

/// Physical field descriptors for `origin`'s struct, **in slot order**, or
/// `None` when the type is not a flat list of single-slot scalar/pointer
/// fields (an inline aggregate, or a slot count differing from
/// `header + fields (+ trailing tag)`: a layout surprise not to guess at).
///
/// Offsets come from the [`AbiLayout`](axle_codegen_llvm_kernel::machine::AbiLayout)
/// oracle the field GEPs use, and each leaf is written at the slot the layout
/// *placed* its field in, through `phys_field_index`, the one logical→physical
/// door; a descriptor can claim neither a wrong offset nor a wrong type. The
/// RTTI `__type_id` slot (leading for a class, trailing for a throwable) is a
/// real `i32`.
fn physical_field_descs(
    cg: &ProgramCodegen<'_, '_>,
    origin: TypeId,
    st: StructRepr<'_>,
) -> Option<Vec<FieldDesc>> {
    let def = cg.type_def(origin)?;
    let user_fields = match def {
        // A value struct has no field inheritance — always path-eligible.
        HirTypeDef::Struct { fields, .. } => fields,
        // A base's fields are FLATTENED into its subclasses, so one physical
        // field lives under two struct nodes and LLVM proves the two views
        // NoAlias: a miscompile `module.verify()` cannot see. Only an
        // inheritance-free class is sound.
        HirTypeDef::Class { fields, base, .. } | HirTypeDef::Exception { fields, base, .. } => {
            if base.is_some() || read::class::has_subclass(cg, origin) {
                return None;
            }
            fields
        }
        // Not accessed as `obj.field`: opt out.
        HirTypeDef::Trait { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => {
            return None
        }
    };
    // Leading header slots (1 for a class's `__type_id`), read as a fact, not
    // re-derived from `phys_field_index(origin, 0)`, which means nothing once
    // sema permutes fields.
    let header_slots = cg.class_header_slots(origin);
    // Only a throwable's `__type_id` trails. A `Tagless` class has no tag at
    // all, and reading "no header" as "trailing tag" would make the slot-count
    // guard refuse every such class.
    let is_class_def = matches!(def, HirTypeDef::Class { .. } | HirTypeDef::Exception { .. });
    let trailing_tag = is_class_def && read::class::is_throwable(cg, origin);
    let n = st.field_count();
    // A divergent slot count (inheritance flattening, a hidden slot) would make
    // the mapping below wrong: skip rather than mis-describe a field.
    let expected = header_slots + user_fields.len() as u32 + u32::from(trailing_tag);
    if n != expected {
        return None;
    }
    let layout = cg.abi_layout();
    // Written where each field was **placed**, never where it was declared:
    // sema's layout is a permutation (an `i32` declared between two `f64`s is
    // emitted after them), and indexing the declaration list by a physical slot
    // would pair a slot's offset with another field's type.
    let mut placed: Vec<Option<FieldDesc>> = Vec::with_capacity(n as usize);
    placed.resize(n as usize, None);
    for phys in 0..header_slots {
        placed[phys as usize] = Some(FieldDesc {
            leaf: AliasClass::I32,
            offset: layout.offset_of_element(st, phys)?,
        });
    }
    if trailing_tag {
        placed[(n - 1) as usize] = Some(FieldDesc {
            leaf: AliasClass::I32,
            offset: layout.offset_of_element(st, n - 1)?,
        });
    }
    for logical in FieldIndex::first(user_fields.len()) {
        let phys = cg.phys_field_index(origin, logical);
        let slot = placed.get_mut(phys as usize)?;
        // Two fields on one slot is not a permutation.
        if slot.is_some() {
            return None;
        }
        *slot = Some(FieldDesc {
            leaf: user_fields[logical.index()].ty.single_slot_alias_class()?,
            offset: layout.offset_of_element(st, phys)?,
        });
    }
    // The count guard makes a `None` slot unreachable; it must not pass silent.
    placed.into_iter().collect()
}

/// Build the path-aware `!tbaa` plan for `origin.field_{logical_index}`,
/// or `None` to keep the flat scheme (the struct is not fully describable as
/// single-slot fields, or the id / index is out of range). The leaf and offset
/// are read back off the struct's own descriptor at the field's slot, so the
/// access tag always agrees with the struct node.
pub(crate) fn field_tbaa_plan(
    cg: &ProgramCodegen<'_, '_>,
    origin: TypeId,
    logical_index: FieldIndex,
) -> Option<FieldTbaaPlan> {
    // Identified by qualified **name**, never a `TypeId`: ids are
    // per-compilation, this metadata outlives one (stdlib blobs merge) and LLVM
    // unifies TBAA nodes by name. A nameless type keeps the flat scheme.
    let type_name = read::class::qualified_name(cg, origin)?;
    let st = cg.resolve_struct_type(origin).ok()?;
    let fields = physical_field_descs(cg, origin, st)?;
    let phys = cg.phys_field_index(origin, logical_index) as usize;
    let &FieldDesc {
        leaf: access,
        offset,
    } = fields.get(phys)?;
    Some(FieldTbaaPlan::new(type_name, fields, access, offset))
}
