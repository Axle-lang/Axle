//! Declare LLVM struct types for each user-defined type in the HIR.
//!
//! Runs before function signatures are declared so `functions::declare` can name
//! `User(TypeId)` in parameter and return types. Declaration is two-phase to
//! handle self-referential and mutually recursive layouts:
//!
//!   1. An **opaque** named struct per type id, so every reference resolves
//!      before its fields are known.
//!   2. `set_body` on each with the concrete field types. Pointer fields already
//!      resolve to an opaque pointer, so the fixup is sound.

use std::collections::{HashMap, HashSet};

use axle_common::{abi, IntKind};
use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;

use axle_hir::program::{HirField, HirProgram, HirTypeDef};

use axle_codegen_llvm_kernel::types::{Packing, Repr};

use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::{read, ProgramCodegen};

use super::union_storage::union_storage;

/// Declares the LLVM struct of every user type in `hir` in the two phases above,
/// then refuses a program whose tagged classes would share a runtime tag.
pub(crate) fn declare_all<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    hir: &'hir HirProgram,
) -> Result<(), CodegenError> {
    for (id, def) in &hir.types {
        let st = cg
            .types()
            .named_struct(&labels::ll_user_struct_name(def.name()));
        cg.mcg.type_mapper.register_user_type(*id, st);
    }
    // Traits carry no stored fields and stay opaque.
    for (id, def) in body_order(cg, hir) {
        let Some(body) = body_field_types(cg, id, def)? else {
            continue;
        };
        // `packed` is a property of the LLVM type: the field order says where
        // everything goes, this says whether bytes may be inserted between them.
        let packing = if read::class::layout_repr(cg, id).is_some_and(|r| r.is_packed()) {
            Packing::Packed
        } else {
            Packing::Padded
        };
        let st = cg
            .mcg
            .type_mapper
            .user_type(id)
            .ok_or_else(|| internal_err(msg::opaque_struct_missing(def_kind(def), id)))?;
        st.set_body(&body, packing);
    }
    refuse_colliding_rtti_tags(cg)
}

/// Refuses a program in which two tagged classes would answer to one runtime
/// tag.
///
/// The tag derives from the class's qualified name (`rtti_tag`), and a hash is
/// not an injection: two names can land on one value, and then an `x is A`
/// answers true for a `B` and a trait `switch` enters `A`'s case holding a `B`,
/// calling a method against the wrong layout. It is checked once, over the
/// classes this program declares.
///
/// Only classes that **carry** a tag are compared: a class stamped
/// [`axle_hir_core::verdict::RttiLayout::Tagless`] has no slot and cannot collide.
///
/// The two tagged families (normal classes keyed by name, throwable ones by
/// `TypeId`) are pooled into one comparison. That errs towards *refusing*: no
/// reader compares a throwable's tag against a normal class's, so pooling can
/// reject a program that would have run, but separating the pools would turn a
/// reader that does span them into a silent wrong dispatch.
fn refuse_colliding_rtti_tags(cg: &ProgramCodegen<'_, '_>) -> Result<(), CodegenError> {
    let tagged = read::class::all_classes(cg)
        .into_iter()
        .filter(|id| cg.class_carries_tag(*id))
        .filter_map(|id| read::class::qualified_name(cg, id).map(|name| (id, name)))
        .map(|(id, name)| cg.rtti_tag_value(id).map(|tag| (name, tag)))
        .collect::<Result<Vec<_>, _>>()?;

    match first_tag_collision(tagged) {
        Some((first, second, tag)) => {
            Err(internal_err(msg::rtti_tag_collision(&first, &second, tag)))
        }
        None => Ok(()),
    }
}

/// The first pair of **distinct** names sharing a tag, if any.
///
/// Split out of the walk so a colliding pair can be tested: a real collision
/// needs an FNV accident, and a refusal never shown to fire is not a gate.
///
/// One name seen twice is not a collision: the same class reached by two ids is
/// one class.
fn first_tag_collision(tagged: Vec<(String, u32)>) -> Option<(String, String, u32)> {
    let mut seen: HashMap<u32, String> = HashMap::new();
    for (name, tag) in tagged {
        if let Some(other) = seen.insert(tag, name.clone()) {
            if other != name {
                return Some((other, name, tag));
            }
        }
    }
    None
}

/// The order phase 2 fills bodies in: a type that stores a child **inside**
/// itself comes after that child.
///
/// Declaration order suffices for pointer fields, since an opaque struct is a
/// good pointee. A sub-object needs more: LLVM cannot size a struct containing an
/// opaque one, so the child's body must exist first.
///
/// A depth-first walk over the inline edges alone, which terminates because
/// `field_inline` dropped every cycle (a class containing itself by value has no
/// size). `visiting` is not a second cycle check; it keeps a cycle that survived
/// from hanging the compiler instead of surfacing a diagnostic elsewhere.
fn body_order<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    hir: &'hir HirProgram,
) -> Vec<(TypeId, &'hir HirTypeDef)> {
    let mut done: HashSet<TypeId> = HashSet::new();
    let mut order: Vec<(TypeId, &HirTypeDef)> = Vec::with_capacity(hir.types.len());
    for (id, _) in &hir.types {
        visit_body(cg, *id, &mut done, &mut HashSet::new(), &mut order);
    }
    order
}

/// Push `id`'s children before `id`. `visiting` holds the current DFS path.
fn visit_body<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: TypeId,
    done: &mut HashSet<TypeId>,
    visiting: &mut HashSet<TypeId>,
    order: &mut Vec<(TypeId, &'hir HirTypeDef)>,
) {
    if done.contains(&id) || !visiting.insert(id) {
        return;
    }
    if read::class::has_inlined_children(cg, id) {
        for logical in FieldIndex::first(read::class::field_count(cg, id)) {
            if let Some(child) = read::class::inlined_child(cg, id, logical) {
                visit_body(cg, child, done, visiting, order);
            }
        }
    }
    let def = cg.type_def(id);
    // An enum's payload storage is *measured* (`enum_body`), and an opaque
    // struct measures zero, so a field naming a user type needs its body first.
    if let Some(HirTypeDef::Enum { variants, .. }) = def {
        for v in variants {
            for field in &v.fields {
                if let HirType::User(child) = field {
                    visit_body(cg, *child, done, visiting, order);
                }
            }
        }
    }
    visiting.remove(&id);
    if done.insert(id) {
        if let Some(def) = def {
            order.push((id, def));
        }
    }
}

/// Reorders a type's field types into the slots sema assigned them.
///
/// The table maps `logical -> slot`, so each type is *placed at* its slot, the
/// direction `phys_field_index` reads ("where did field N go"). A type sema
/// declined to permute has no entry and comes back untouched.
///
/// A table that is **not a permutation** is refused — including one shorter
/// than the field list: reading a missing entry would index past the table, and
/// two fields on one slot is a layout every access then addresses wrongly, with
/// no diagnostic. It cannot happen by construction (one pass writes the table,
/// as a sort); the refusal keeps an impossible state from becoming a silent one.
fn permute<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    id: TypeId,
    tys: Vec<Repr<'ctx>>,
) -> Result<Vec<Repr<'ctx>>, CodegenError> {
    let Some(slots) = read::class::field_slots(cg, id) else {
        return Ok(tys);
    };
    place_by_slot(slots, tys).ok_or_else(|| internal_err(msg::field_slots_not_a_permutation(id)))
}

/// Place each item at the slot `slots` gives it, or `None` when the table is
/// not a permutation of the item indices: an entry missing, two items on one
/// slot, or a slot past the end.
fn place_by_slot<T>(slots: &[u32], items: Vec<T>) -> Option<Vec<T>> {
    let mut placed: Vec<Option<T>> = items.iter().map(|_| None).collect();
    for (logical, item) in items.into_iter().enumerate() {
        let slot = usize::try_from(*slots.get(logical)?).ok()?;
        if slot >= placed.len() || placed[slot].is_some() {
            return None;
        }
        placed[slot] = Some(item);
    }
    placed.into_iter().collect()
}

/// The LLVM type of a `__type_id` slot at the width of `kind`, which each
/// placement takes from its own contract.
fn tag_slot<'ctx>(cg: &ProgramCodegen<'ctx, '_>, kind: IntKind) -> Repr<'ctx> {
    cg.types().int_of(kind).into()
}

/// LLVM field types for a type def's body, or `None` when the type stays opaque
/// (traits). Field order follows the slots sema assigned; `phys_field_index`
/// translates the source-level index at every access.
///
/// A `Class` carries the hidden `__type_id` slot **leading** (index 0) when
/// normal, so its tag is readable through a polymorphic receiver, and
/// **trailing** when throwable, keeping the runtime's `ExceptionPayload {
/// message@0, type_id@8 }` ABI; `rtti_tag` owns the offset, the access and the
/// resulting field shift. `Enum` is a lone tag at its backing width, plus a
/// payload union when a variant has fields (see `aggregates::scoped_path`);
/// `Alias` wraps its resolved target in a single field to give LLVM a concrete
/// layout.
fn body_field_types<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    id: TypeId,
    def: &HirTypeDef,
) -> Result<Option<Vec<Repr<'ctx>>>, CodegenError> {
    let body = match def {
        HirTypeDef::Struct { fields, .. } => permute(cg, id, map_field_types(cg, id, fields)?)?,
        HirTypeDef::Class { fields, .. } | HirTypeDef::Exception { fields, .. } => {
            // Permuted before the tag is placed, so the header stays outside the
            // packing, as in `phys_field_index`.
            let mut tys = permute(cg, id, map_field_types(cg, id, fields)?)?;
            // Each placement takes its width from its own contract; they happen
            // to coincide.
            if cg.class_has_rtti_header(id) {
                tys.insert(0, tag_slot(cg, abi::rtti::TAG_KIND));
            } else if read::class::is_throwable(cg, id) {
                // Trailing, so `message` stays at offset 0; this slot is the class
                // id the exception registry binds, not a name-derived tag.
                tys.push(tag_slot(cg, abi::EXCEPTION_CLASS_ID_KIND));
            }
            // A `Tagless` class carries no slot.
            tys
        }
        HirTypeDef::Enum {
            backing, variants, ..
        } => enum_body(cg, backing, variants)?,
        HirTypeDef::Alias { target, .. } => vec![cg.mcg.type_mapper.map(target)?],
        HirTypeDef::Trait { .. } => return Ok(None),
    };
    Ok(Some(body))
}

/// LLVM body for an enum: `{ iN }` when every variant is nullary, else
/// `{ iN tag, [K x iA] storage }`, an inline tagged union sized to the largest
/// variant payload. A variant's payload is addressed by GEPing its field struct
/// off `storage`.
fn enum_body<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    backing: &axle_hir_core::ty::HirType,
    variants: &[axle_hir::program::HirEnumVariant],
) -> Result<Vec<Repr<'ctx>>, CodegenError> {
    let tag = cg.mcg.type_mapper.map(backing)?;
    if variants.iter().all(|v| v.fields.is_empty()) {
        return Ok(vec![tag]);
    }
    let layout = cg.abi_layout();
    let mut max_size = 0u64;
    let mut max_align = 1u32;
    for v in variants {
        if v.fields.is_empty() {
            continue;
        }
        let field_tys = v
            .fields
            .iter()
            .map(|t| cg.mcg.type_mapper.map(t))
            .collect::<Result<Vec<_>, _>>()?;
        let st = cg.types().struct_of(&field_tys, Packing::Padded);
        max_size = max_size.max(layout.abi_size(st));
        max_align = max_align.max(layout.abi_alignment(st));
    }
    Ok(vec![tag, union_storage(cg, max_size, max_align)?.into()])
}

/// Maps each `HirField` of `host` to its LLVM type, in declaration order.
///
/// A child sema folded into its parent is a `%T.Child` in the struct although its
/// `HirType` is `HeapOwned<Child>`, a pointer: the declaration says one thing and
/// `inline_fields` decided the storage.
fn map_field_types<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    host: TypeId,
    fields: &[HirField],
) -> Result<Vec<Repr<'ctx>>, CodegenError> {
    FieldIndex::numbered(fields)
        .map(
            |(logical, f)| match read::class::inlined_child(cg, host, logical) {
                Some(child) => cg.resolve_struct_type(child).map(Repr::from),
                None => cg.mcg.type_mapper.map(&f.ty),
            },
        )
        .collect()
}

/// The source keyword of a type definition, for the `opaque_struct_missing`
/// diagnostic.
fn def_kind(def: &HirTypeDef) -> &'static str {
    match def {
        HirTypeDef::Struct { .. } => "record",
        HirTypeDef::Class { .. } => "class",
        HirTypeDef::Exception { .. } => "exception",
        HirTypeDef::Enum { .. } => "enum",
        HirTypeDef::Alias { .. } => "alias",
        HirTypeDef::Trait { .. } => "trait",
    }
}

#[cfg(test)]
mod tests {
    use super::{first_tag_collision, place_by_slot};

    /// A permutation places every item at the slot the table names, so the
    /// physical order is the table's and not the declaration's.
    #[test]
    fn test_place_by_slot_permutation_reorders_the_items() {
        assert_eq!(place_by_slot(&[1, 0], vec!["a", "b"]), Some(vec!["b", "a"]));
    }

    /// A slot past the end is refused rather than indexed, and so is a second
    /// item claiming a slot already taken.
    #[test]
    fn test_place_by_slot_out_of_range_and_duplicate_are_refused() {
        assert_eq!(place_by_slot(&[0, 2], vec!["a", "b"]), None);
        assert_eq!(place_by_slot(&[0, 0], vec!["a", "b"]), None);
    }

    /// A table shorter than the field list is a refusal, not a panic: the
    /// missing entry names no slot, and reading one would index past the slice.
    #[test]
    fn test_place_by_slot_short_table_is_refused() {
        assert_eq!(place_by_slot(&[0], vec!["a", "b"]), None);
    }

    /// Two classes deriving to one tag are named back, so the accident is a
    /// build-time message instead of an `x is A` that answers true for a `B`.
    #[test]
    fn test_first_tag_collision_two_names_on_one_tag_are_reported() {
        let found = first_tag_collision(vec![
            ("std/io.Reader".to_string(), 7),
            ("std/net.Writer".to_string(), 9),
            ("app.Parser".to_string(), 7),
        ]);
        assert_eq!(
            found,
            Some(("std/io.Reader".to_string(), "app.Parser".to_string(), 7))
        );
    }

    /// Distinct tags are accepted, so the gate is not one that always fires.
    #[test]
    fn test_first_tag_collision_distinct_tags_are_accepted() {
        let found = first_tag_collision(vec![
            ("std/io.Reader".to_string(), 7),
            ("std/net.Writer".to_string(), 9),
        ]);
        assert_eq!(found, None);
    }

    /// One class reached twice is one class: the check is on the name, not
    /// the repeat.
    #[test]
    fn test_first_tag_collision_one_name_seen_twice_is_not_a_collision() {
        let found = first_tag_collision(vec![
            ("std/io.Reader".to_string(), 7),
            ("std/io.Reader".to_string(), 7),
        ]);
        assert_eq!(found, None);
    }
}
