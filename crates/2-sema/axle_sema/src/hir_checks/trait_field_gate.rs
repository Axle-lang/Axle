//! E0709 — a trait-typed field holding a class implementer is not fully
//! lowered.
//!
//! A trait-typed value is a plain object pointer dispatched off its runtime
//! `__type_id` header (`HirCallTarget::TraitMethod`), and a trait-typed *field*
//! lowers its storage to that pointer too (`decl_types` / `types.rs` route
//! `User(trait)` through `trait_type_ids` to an opaque pointer slot). Two
//! cases behave very differently:
//!
//! - A **value** coerced into the trait (a primitive / `struct` / `enum`) is
//!   boxed at the argument / var-init / return / element boundary
//!   (`calls::trait_box`, §5.11.5) into a header-carrying box class, then
//!   stored in the field. That box is memory-safe (no double-free, no
//!   dangle); reached through a trait-typed field it is *conservatively
//!   leaked*, a documented limitation — but it **works**
//!   (`compile_pass/oop/primitive_to_trait_value_escaping.axle`). This case
//!   is NOT gated.
//! - A **class** implementer stored into the field is where the contract
//!   breaks: `type_def::lower_field` drops the field's ownership qualifier
//!   (the parser collapses `own` / `shared` onto a `StructField.is_shared`
//!   bool sema never consults), so an `own` field would leak its object and a
//!   `shared` one is never refcount-balanced — the resource silently leaks
//!   with no diagnostic. This is the "trait-typed owned field" case tracked in
//!   the roadmap; rather than ship the leak behind a green build, sema rejects
//!   it here with **E0709**.
//!
//! The two are told apart by their implementor surface: a synthesised box
//! class is recorded in `HirProgram::trait_box_rows` (`box_class`), so a
//! `(trait, class)` row in `trait_dispatch_rows` whose class is **not** a box is a
//! genuine class implementer — the gated case. A trait implemented only
//! through boxes (a primitive / value type) is left alone.
//!
//! Partitioned against E0605 (`value_trait_use`): a trait with **no**
//! implementor at all is E0605 (unusable value type, which also visits the
//! field position); a trait with a genuine class implementer is E0709 here.
//!
//! Entry/exit: runs after `hir_analyses::{trait_dispatch_rows, trait_box_synth}`
//! (the implementor + box surfaces are final), alongside `value_trait_use`; it
//! only pushes diagnostics, never mutating the program. Gated off the LSP /
//! stdlib paths by its caller (`pipeline::orchestrate`).

use std::collections::HashSet;

use axle_hir::{HirProgram, HirTypeDef, TypeId};

use crate::error::SemanticError;

/// Reject every trait-typed field whose trait has a genuine (non-box) class
/// implementer — the case whose dropped `own` / `shared` ownership would leak.
/// One E0709 per offending field, pointing at the field's declaration span.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    // Synthesised value→trait box classes (§5.11.5). A trait implemented only
    // through these is the memory-safe boxed-value field case, not gated.
    let box_classes: HashSet<TypeId> = program.trait_box_rows.iter().map(|r| r.box_class).collect();
    // Traits with at least one genuine (non-box) class implementer — the set a
    // trait-typed field is gated against. `trait_dispatch_rows` is keyed
    // `(trait, class)`; a class not in `box_classes` is a real implementer.
    let mut gated_traits: HashSet<TypeId> = HashSet::new();
    for (trait_id, class_id) in program.trait_dispatch_rows.keys() {
        if !box_classes.contains(class_id) {
            gated_traits.insert(*trait_id);
        }
    }

    for (_, def) in &program.types {
        let (HirTypeDef::Class { fields, .. }
        | HirTypeDef::Exception { fields, .. }
        | HirTypeDef::Struct { fields, .. }) = def
        else {
            continue;
        };
        for field in fields {
            // `peel_class_id` strips pointer / nullable wrappers to a bare
            // `User(id)`, so this fires whether the trait field stays bare
            // `User(trait)` (today) or is later wrapped by an ownership tier.
            // It does NOT peel arrays, so a `Trait[]` field is out of scope.
            let Some(trait_id) = field.ty.peel_class_id() else {
                continue;
            };
            if !gated_traits.contains(&trait_id) {
                continue;
            }
            // `gated_traits` only holds trait ids (drawn from `trait_dispatch_rows`
            // trait keys), so this match always succeeds; it reads the name.
            let HirTypeDef::Trait { name, .. } = program.type_def(trait_id) else {
                continue;
            };
            errors.push(SemanticError::trait_typed_field_unlowered(
                &field.name,
                name,
                field.span,
            ));
        }
    }
}
