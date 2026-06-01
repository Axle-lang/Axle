//! Pass 2.5 — order-independent inherited field layouts.
//!
//! Pass 3 (`lower_declarations`) lowers each class's method/ctor bodies
//! immediately after recording its field layout, resolving every
//! `this.field` / `e.field` access to a slot index off
//! `field_layouts[class]`. A subclass declared *before* its base would
//! therefore see an own-only layout (the base layout isn't recorded
//! yet) and fail inherited access with "field not found".
//!
//! This pass records every user class's flattened layout in base-first
//! order *before* any body lowers, so `class_def`'s prepend always
//! finds the base and inherited field access reads the complete layout
//! regardless of source declaration order. `class_def` still recomputes
//! and overwrites these entries with the canonical full-resolution
//! layout; this pass only guarantees availability.
//!
//! Field types are resolved through `resolve_type_silent` — the
//! informational path pass 2 already uses — so this pass emits no
//! diagnostics and triggers no stdlib synthesis; pass 3 remains the
//! single source of type-resolution diagnostics.

use std::collections::{HashMap, HashSet};

use crate::hir_builder::ctx::{FieldLayoutEntry, LowerCtx};
use crate::hir_builder::type_def::{as_named, layout};
use crate::hir_builder::types::resolve_type_silent;
use axle_ast::declaration::{ClassDecl, ClassMember, DeclarationKind};
use axle_ast::Program;
use axle_common::limits::MAX_INHERITANCE_DEPTH;
use axle_hir::TypeId;

/// Record the flattened field layout of every user class in base-first
/// order. See the module docs.
pub(in crate::hir_builder) fn preregister_field_layouts(ctx: &mut LowerCtx, ast: &Program) {
    // Map each user class's registered `TypeId` to its declaration so
    // the base-first recursion can reach a base declared later in
    // source. Duplicate names collapse onto one id — that's already an
    // E0003 diagnosed elsewhere.
    let classes: HashMap<TypeId, &ClassDecl> = ast
        .declarations
        .iter()
        .filter_map(|d| match &d.kind {
            DeclarationKind::Class(c) => ctx.naming.ids.lookup_type(&c.name).map(|id| (id, c)),
            _ => None,
        })
        .collect();

    let mut done: HashSet<TypeId> = HashSet::new();
    for (&id, decl) in &classes {
        ensure_layout(ctx, id, decl, &classes, &mut done, 0);
    }
}

/// Record `id`'s flattened layout, recursing into a user base first so
/// its layout is available for the prepend. Bounded by
/// `MAX_INHERITANCE_DEPTH` and the `done` set against a malformed cyclic
/// chain.
fn ensure_layout(
    ctx: &mut LowerCtx,
    id: TypeId,
    decl: &ClassDecl,
    classes: &HashMap<TypeId, &ClassDecl>,
    done: &mut HashSet<TypeId>,
    depth: usize,
) {
    if depth > MAX_INHERITANCE_DEPTH || !done.insert(id) {
        return;
    }
    let base_id = decl
        .base_class
        .as_ref()
        .and_then(as_named)
        .and_then(|n| ctx.naming.ids.lookup_type(n));
    // A user base must be flattened first; a stdlib base's layout was
    // already written by `stdlib_class::synthesize`, which runs for every
    // referenced stdlib type during the earlier base/import synthesis.
    if let Some(bid) = base_id {
        if let Some(bdecl) = classes.get(&bid) {
            ensure_layout(ctx, bid, bdecl, classes, done, depth + 1);
        }
    }
    let own_layout: Vec<FieldLayoutEntry> = decl
        .members
        .iter()
        .filter_map(|m| match m {
            ClassMember::Field(f) => Some(FieldLayoutEntry {
                name: f.name.clone(),
                ty: resolve_type_silent(ctx, &f.field_type, f.span),
                visibility: f.visibility,
                is_readonly: f.is_readonly,
            }),
            _ => None,
        })
        .collect();
    let base_layout = base_id
        .and_then(|bid| ctx.naming.sigs.field_layouts.get(&bid).cloned())
        .unwrap_or_default();
    let flattened = layout::prepend_base_layout(&base_layout, &own_layout);
    ctx.naming.sigs.field_layouts.insert(id, flattened);
}
