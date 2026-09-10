//! Declare LLVM struct types for each user-defined type in the HIR.
//!
//! Runs before function signature declaration so
//! `function::declare` can reference `User(TypeId)` in parameter
//! and return types. Declaration is two-phase to handle
//! self-referential / mutually-recursive layouts:
//!
//!   1. Create an **opaque** named struct for every type id.
//!      This gives every reference a resolvable LLVM type even
//!      before its fields are known.
//!   2. Walk back over the types and `set_body` on each with the
//!      concrete field LLVM types. Pointer fields already resolve
//!      to an opaque LLVM pointer, so the fixup is trivially
//!      sound.

use std::collections::HashMap;
use std::collections::HashSet;

use inkwell::types::{ArrayType, BasicType, BasicTypeEnum};

use axle_codegen_kernel::array_type_of;
use axle_common::{abi, IntKind};
use axle_hir::{HirField, HirProgram, HirType, HirTypeDef, TypeId};

use super::{read, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};

pub(super) fn declare_all<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    hir: &'hir HirProgram,
) -> Result<(), CodegenError> {
    // Phase 1 — one opaque named struct per type id, so Phase 2 can
    // reference any `User(TypeId)` (including self- and mutually-
    // recursive layouts) before its body is known.
    for (id, def) in &hir.types {
        let st = cg
            .context
            .opaque_struct_type(&crate::labels::ll_user_struct_name(type_name(def)));
        cg.mcg.type_mapper.register_user_type(id.0, st);
    }
    // Phase 2 — set each concrete body. Traits carry no stored
    // fields (vtable lowering is a later pass) and stay opaque; every
    // other variant resolves its Phase-1 struct and fills it.
    for (id, def) in body_order(cg, hir) {
        let Some(body) = body_field_types(cg, id, def)? else {
            continue;
        };
        // `packed` is a property LLVM takes on the type rather than an
        // arrangement it can be handed: the field order already says where
        // everything goes, and this says whether it may insert bytes between
        // them. Read off the stamped repr — a type that promised nothing pads
        // as LLVM sees fit, which is what it has always done.
        let packed = read::class::layout_repr(cg, id).is_some_and(|r| r.is_packed());
        let st = cg
            .mcg
            .type_mapper
            .user_type(id.0)
            .ok_or_else(|| internal_err(msg::opaque_struct_missing(def_kind(def), id)))?;
        st.set_body(&body, packed);
    }
    refuse_colliding_rtti_tags(cg)
}

/// Refuse a program in which two tagged classes would answer to one runtime
/// tag.
///
/// The tag is derived from the class's qualified name (`rtti_tag`), and a
/// derivation is not an injection: two names can land on one value. What that
/// costs is not a near miss — an `x is A` would answer true for a `B`, and a
/// trait `switch` would enter `A`'s case holding a `B`, calling a method
/// against the wrong layout. So it is checked rather than assumed, once, over
/// the classes this program actually declares.
///
/// Only classes that **carry** a tag are compared: a monomorphic class
/// (`tagless_classes`) has no slot, so it answers to no tag and cannot
/// collide with anything.
///
/// The two tagged families — normal classes keyed by name, throwable ones
/// keyed by `TypeId` — are pooled into one comparison rather than checked
/// apart. That runs conservative *towards refusing*: no reader compares a
/// throwable's tag against a normal class's today, so pooling can reject a
/// program that would have run. The direction is deliberate — the slot is one
/// `i32` and the refusal is a build-time message, while separating the pools
/// would make a future reader that does span them a wrong dispatch with nothing
/// red.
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
/// Split out from the walk it serves so the detection can be exercised on a
/// colliding pair: the walk cannot produce one on demand — two classes always
/// have two qualified names, so a real collision needs an FNV accident — and a
/// refusal never shown to fire is not a gate.
///
/// One name seen twice is not a collision: the same class reached by two ids is
/// still one class, and refusing that would reject a correct program.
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

/// The order Phase 2 must fill bodies in: a type that stores a child **inside**
/// itself comes after that child.
///
/// Declaration order is enough for every pointer field — a Phase-1 opaque
/// struct is a perfectly good pointee, which is what makes mutual recursion
/// work at all. It is not enough for a sub-object: LLVM cannot size a struct
/// that contains an opaque one, so the child's body has to exist first.
///
/// A depth-first walk over the inline edges alone, which terminates because
/// `field_inline` already dropped every cycle — a class containing itself by
/// value has no size, and that is the analysis's problem, not this one's. The
/// `visiting` guard is not a second cycle check; it is what keeps a cycle that
/// somehow survived from hanging the compiler instead of producing a diagnostic
/// elsewhere.
fn body_order<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    hir: &'hir HirProgram,
) -> Vec<(TypeId, &'hir HirTypeDef)> {
    let mut done: HashSet<TypeId> = HashSet::new();
    let mut order: Vec<(TypeId, &HirTypeDef)> = Vec::with_capacity(hir.types.len());
    for (id, _) in &hir.types {
        visit_body(cg, hir, *id, &mut done, &mut HashSet::new(), &mut order);
    }
    order
}

/// Push `id`'s children before `id`. `visiting` holds the current DFS path.
fn visit_body<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    hir: &'hir HirProgram,
    id: TypeId,
    done: &mut HashSet<TypeId>,
    visiting: &mut HashSet<TypeId>,
    order: &mut Vec<(TypeId, &'hir HirTypeDef)>,
) {
    if done.contains(&id) || !visiting.insert(id) {
        return;
    }
    if read::class::has_inlined_children(cg, id) {
        for logical in 0..field_count_of(hir, id) {
            if let Some(child) = read::class::inlined_child(cg, id, logical) {
                visit_body(cg, hir, child, done, visiting, order);
            }
        }
    }
    let def = hir.types.iter().find(|(t, _)| *t == id).map(|(_, d)| d);
    // An enum's payload storage is *measured*, not referenced: `enum_body`
    // maps each variant's field types, builds the widest of them, and asks
    // the target for its size and alignment. A field naming another user
    // type therefore needs that type's body already set — an opaque struct
    // measures zero, so the union comes out too small and every field past
    // the first is addressed outside it. That is a wrong layout, not a
    // build error: the program links and reads garbage. The inline-children
    // walk above does not cover it, because a payload is not an inlined
    // child; it is the same "LLVM cannot size an opaque struct" constraint
    // reached by a second road.
    if let Some(HirTypeDef::Enum { variants, .. }) = def {
        for v in variants {
            for field in &v.fields {
                if let HirType::User(child) = field {
                    visit_body(cg, hir, *child, done, visiting, order);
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

/// Declared field count of `id`, read off the program rather than through the
/// codegen context so [`body_order`] can run before any body is set.
fn field_count_of(hir: &HirProgram, id: TypeId) -> u32 {
    hir.types
        .iter()
        .find(|(t, _)| *t == id)
        .map(|(_, def)| match def {
            HirTypeDef::Struct { fields, .. }
            | HirTypeDef::Class { fields, .. }
            | HirTypeDef::Exception { fields, .. } => fields.len() as u32,
            _ => 0,
        })
        .unwrap_or(0)
}

/// Reorder a type's field types into the slots sema assigned them.
///
/// The permutation is `logical -> slot`, so each type is *placed at* its slot
/// rather than read from it — keeping the table in the direction every other
/// reader wants, since `phys_field_index` answers "where did field N go" and
/// nothing asks "what lives in slot N".
///
/// A type sema declined to permute has no entry and comes back untouched: the
/// identity is the default at every step of this feature, so a packing that
/// does not happen costs density and nothing else.
///
/// A table that is **not a permutation** is the one case that cannot be waved
/// through. Two fields on one slot is a layout every access then addresses
/// wrongly, with no diagnostic and no crash — the most expensive shape of bug
/// this compiler can produce. It is unreachable by construction (one pass
/// writes the table, as a sort), so this is not a defence against sema; it is a
/// refusal to let an impossible state become a silent one.
fn permute<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    id: TypeId,
    tys: Vec<BasicTypeEnum<'ctx>>,
) -> Result<Vec<BasicTypeEnum<'ctx>>, CodegenError> {
    let Some(slots) = read::class::field_slots(cg, id) else {
        return Ok(tys);
    };
    // `None` marks a slot nothing has claimed; a duplicate slot therefore
    // leaves one behind, and the collect below is what reports it.
    let mut placed: Vec<Option<BasicTypeEnum<'ctx>>> = vec![None; tys.len()];
    for (logical, ty) in tys.into_iter().enumerate() {
        let slot = slots[logical] as usize;
        if slot >= placed.len() || placed[slot].is_some() {
            return Err(internal_err(msg::field_slots_not_a_permutation(id)));
        }
        placed[slot] = Some(ty);
    }
    placed
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| internal_err(msg::field_slots_not_a_permutation(id)))
}

/// The LLVM type of a class's `__type_id` slot, at the width its contract
/// declares. A function rather than a shared binding so the two placements
/// cannot end up reading one.
fn tag_slot<'ctx>(cg: &ProgramCodegen<'ctx, '_>, kind: IntKind) -> BasicTypeEnum<'ctx> {
    cg.ir().int_type_of(kind).as_basic_type_enum()
}

/// LLVM field types for a type def's body, or `None` when the type is
/// left opaque (traits). Field order follows the slots sema assigned; the
/// user-visible index is translated by `phys_field_index` at every access.
///
/// Per variant: `Class` carries the hidden `__type_id` RTTI slot —
/// **leading** (index 0) for a normal class so its tag is readable through
/// a polymorphic receiver, **trailing** for a throwable class so it keeps
/// the runtime's `ExceptionPayload { message@0, type_id@8 }` ABI. The slot
/// offset, read / write, and the resulting user-field shift are owned by
/// `rtti_tag`. `Enum` is a lone tag at its backing width (see
/// `aggregates::scoped_path`); `Alias` wraps its resolved target in a
/// single field so LLVM has a concrete layout even though `types::map`
/// resolves the alias directly.
fn body_field_types<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    id: TypeId,
    def: &HirTypeDef,
) -> Result<Option<Vec<BasicTypeEnum<'ctx>>>, CodegenError> {
    let body = match def {
        HirTypeDef::Struct { fields, .. } => permute(cg, id, map_field_types(cg, id, fields)?)?,
        HirTypeDef::Class { fields, .. } | HirTypeDef::Exception { fields, .. } => {
            // Permuted before the tag is placed, so the header stays outside
            // the packing — `phys_field_index` composes the two the same way.
            let mut tys = permute(cg, id, map_field_types(cg, id, fields)?)?;
            // The two placements answer to two different contracts, and each
            // slot takes its width from the one it answers to. They agree
            // today; spelling one width for both would be the reader's word
            // for it rather than either contract's.
            if cg.class_has_rtti_header(id) {
                // Polymorphic normal class: leading `__type_id` header at
                // index 0, readable through any base/trait-typed receiver.
                tys.insert(0, tag_slot(cg, abi::rtti::TAG_KIND));
            } else if read::class::is_throwable(cg, id) {
                // Throwable class: trailing tag, preserving `message@0` for
                // the runtime `ExceptionPayload` ABI — so this slot is the
                // exception class id the registry hands the runtime, not a
                // name-derived tag.
                tys.push(tag_slot(cg, abi::EXCEPTION_CLASS_ID_KIND));
            }
            // Otherwise a monomorphic class (`tagless_classes`): its tag is
            // never read, so it carries no slot — fields map 1:1.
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
/// `{ iN tag, [K x iA] storage }` — an inline tagged union sized to the
/// largest variant payload (a value type, never heap-allocated). A
/// variant's payload is addressed by GEPing its field struct off `storage`.
fn enum_body<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    backing: &axle_hir::HirType,
    variants: &[axle_hir::HirEnumVariant],
) -> Result<Vec<BasicTypeEnum<'ctx>>, CodegenError> {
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
        let st = cg.context.struct_type(&field_tys, false);
        max_size = max_size.max(layout.abi_size(&st));
        max_align = max_align.max(layout.abi_alignment(&st));
    }
    Ok(vec![
        tag,
        union_storage(cg, max_size, max_align)?.as_basic_type_enum(),
    ])
}

/// `[K x iA]` storage covering `size` bytes at `align` alignment — the
/// classic C-union emulation: an array of the max-alignment integer, so the
/// block is `align`-aligned and at least `size` bytes wide.
fn union_storage<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    size: u64,
    align: u32,
) -> Result<ArrayType<'ctx>, CodegenError> {
    let (elem, elem_bytes) = match align {
        1 => (cg.context.i8_type(), 1u64),
        2 => (cg.context.i16_type(), 2),
        4 => (cg.context.i32_type(), 4),
        _ => (cg.context.i64_type(), 8),
    };
    // The same conversion door as every other array type, re-worded: what is
    // too large here is a union's storage, not an element count a user wrote.
    array_type_of(elem, size.div_ceil(elem_bytes).max(1))
        .map_err(|_| internal_err(msg::UNION_STORAGE_TOO_LARGE))
}

/// Map each `HirField` of `host` to its LLVM type, in declaration order.
///
/// One field type does not come from the field's own `HirType`: a child sema
/// folded into its parent is a `%T.Child` sitting in the struct, where
/// `HeapOwned<Child>` still spells a pointer. The type is the *declaration*; the
/// storage is what `inline_fields` decided, and this is where the two part.
fn map_field_types<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    host: TypeId,
    fields: &[HirField],
) -> Result<Vec<BasicTypeEnum<'ctx>>, CodegenError> {
    fields
        .iter()
        .enumerate()
        .map(
            |(logical, f)| match read::class::inlined_child(cg, host, logical as u32) {
                Some(child) => cg
                    .resolve_struct_type(child)
                    .map(|st| st.as_basic_type_enum()),
                None => cg.mcg.type_mapper.map(&f.ty),
            },
        )
        .collect()
}

/// Source-level keyword for a type definition, used as the variant
/// label in the `opaque_struct_missing` diagnostic.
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

fn type_name(def: &HirTypeDef) -> &str {
    match def {
        HirTypeDef::Struct { name, .. }
        | HirTypeDef::Class { name, .. }
        | HirTypeDef::Exception { name, .. }
        | HirTypeDef::Trait { name, .. }
        | HirTypeDef::Enum { name, .. }
        | HirTypeDef::Alias { name, .. } => name,
    }
}

#[cfg(test)]
mod tests {
    use super::first_tag_collision;

    /// The gate's whole reason to exist: two classes deriving to one tag are
    /// named back, so the accident is a build-time message instead of an `x is
    /// A` that answers true for a `B`.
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

    /// A program whose tags are all distinct is accepted — the half that
    /// distinguishes a gate from a refusal that always fires.
    #[test]
    fn test_first_tag_collision_distinct_tags_are_accepted() {
        let found = first_tag_collision(vec![
            ("std/io.Reader".to_string(), 7),
            ("std/net.Writer".to_string(), 9),
        ]);
        assert_eq!(found, None);
    }

    /// One class reached twice is still one class. Refusing it would reject a
    /// correct program, so the check is on the name and not on the repeat.
    #[test]
    fn test_first_tag_collision_one_name_seen_twice_is_not_a_collision() {
        let found = first_tag_collision(vec![
            ("std/io.Reader".to_string(), 7),
            ("std/io.Reader".to_string(), 7),
        ]);
        assert_eq!(found, None);
    }
}
