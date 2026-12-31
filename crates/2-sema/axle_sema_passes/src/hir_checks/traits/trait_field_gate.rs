//! E0709 — a trait-typed field holding a class declarer is not fully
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
//!   (`calls::traits::trait_box`) into a header-carrying box class, then
//!   stored in the field. That box is memory-safe (no double-free, no
//!   dangle); reached through a trait-typed field it is *conservatively
//!   leaked*, a documented limitation — but it **works**
//!   (`compile_pass/oop/primitive_to_trait_value_escaping.axle`). This case
//!   is NOT gated.
//! - A **class** declarer stored into the field is where the contract
//!   breaks: a field's ownership is its type, and a trait-typed field has no
//!   class to release, so the object stored into it is conservatively leaked
//!   and never refcount-balanced — the resource silently leaks with no
//!   diagnostic. This is the "trait-typed owned field" case; rather than ship
//!   the leak behind a green build, sema rejects it here with **E0709**.
//!
//! The two are told apart by their declarer surface: a synthesised box
//! class is recorded in `HirProgram::trait_box_rows` (`box_class`), so a
//! `(trait, class)` row in `trait_dispatch_rows` whose class is **not** a box is a
//! genuine class declarer — the gated case. A trait implemented only
//! through boxes (a primitive / value type) is left alone.
//!
//! A struct that stands for an owning tuple is left alone too: its author wrote no
//! field to change. The part held through the trait is not released, which
//! `hir_passes::memory::owning_tuples` files in the decision journal.
//!
//! So is the frame of a machine, whose fields are the parameters and the locals of a
//! function that waits.
//!
//! Partitioned against E0605 (`value_trait_use`): a trait with **no**
//! declarer at all is E0605 (unusable value type, which also visits the
//! field position); a trait with a genuine class declarer is E0709 here.
//!
//! Entry/exit: runs after `hir_analyses::{trait_dispatch_rows, trait_box_synth}`
//! (the declarer + box surfaces are final), alongside `value_trait_use`; it
//! only pushes diagnostics, never mutating the program. Gated off the LSP /
//! stdlib paths by its caller (`pipeline::orchestrate`).

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;

use axle_hir::program::{HirProgram, HirTypeDef};

use crate::error::SemanticError;

/// Reject every trait-typed field whose trait has a genuine (non-box) class
/// declarer — the case whose dropped `own` / `shared` ownership would leak.
/// One E0709 per offending field, pointing at the field's declaration span.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    // Synthesised value→trait box classes. A trait implemented only
    // through these is the memory-safe boxed-value field case, not gated.
    let box_classes: HashSet<TypeId> = program.trait_box_rows.iter().map(|r| r.box_class).collect();
    // Traits with at least one genuine (non-box) class declarer — the set a
    // trait-typed field is gated against. `trait_dispatch_rows` is keyed
    // `(trait, class)`; a class not in `box_classes` is a real declarer.
    let mut gated_traits: HashSet<TypeId> = HashSet::new();
    for (trait_id, class_id) in program.trait_dispatch_rows.keys() {
        if !box_classes.contains(class_id) {
            gated_traits.insert(*trait_id);
        }
    }

    let frames = program.machine_frames();
    for (id, def) in &program.types {
        if program.tuple_structs.contains(id) || frames.contains(id) {
            continue;
        }
        let (HirTypeDef::Class { fields, .. }
        | HirTypeDef::Exception { fields, .. }
        | HirTypeDef::Struct { fields, .. }) = def
        else {
            continue;
        };
        for field in fields {
            // `peel_class_id` strips pointer / nullable wrappers to a bare
            // `User(id)`, so this fires whether the trait field stays bare
            // `User(trait)` or is wrapped by an ownership tier.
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

#[cfg(test)]
#[path = "trait_field_gate_tests.rs"]
mod tests;
