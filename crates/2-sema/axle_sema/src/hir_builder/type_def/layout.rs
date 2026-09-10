//! Inherited-field-layout flattening — the single composer that
//! prepends a base class's fields onto a derived class's own fields.
//!
//! Pipeline role: shared by stdlib-class synthesis
//! (`stdlib_class::synthesize`), the user-class lowerer
//! (`type_def::class`), and the order-independent layout pre-pass
//! (`passes::preregister_field_layouts`). Entry: a base class's
//! already-flattened layout plus the derived class's own
//! fields/layout. Exit: the flattened field list / layout with each
//! field name occupying exactly one slot.
//!
//! A name the derived class re-declares shadows the inherited slot, so
//! the inherited entry is dropped — keeping an inherited `message` at
//! the single stable offset the native `ExceptionPayload` ABI depends
//! on even when a subclass re-declares it.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir::HirField;

use crate::hir_builder::ctx::FieldLayoutEntry;
use crate::hir_builder::type_def::ast_visibility_to_hir;

/// Prepend `base_layout`'s entries to `own_layout`, skipping any name
/// the derived class re-declares. Single source of the
/// own-shadows-inherited dedup rule for both the field list and the
/// layout.
pub(in crate::hir_builder) fn prepend_base_layout(
    base_layout: &[FieldLayoutEntry],
    own_layout: &[FieldLayoutEntry],
) -> Vec<FieldLayoutEntry> {
    let own_names: HashSet<&str> = own_layout.iter().map(|e| e.name.as_str()).collect();
    let mut layout = Vec::with_capacity(base_layout.len() + own_layout.len());
    layout.extend(
        base_layout
            .iter()
            .filter(|e| !own_names.contains(e.name.as_str()))
            .cloned(),
    );
    layout.extend(own_layout.iter().cloned());
    layout
}

/// Flatten a derived class's `own_fields` / `own_layout` over its
/// immediate base's already-flattened `base_layout`. Inherited fields
/// have no source form in the derived declaration, so they are
/// attributed to `inherited_span` (the subclass reference site) rather
/// than a `(0, 0)` sentinel.
pub(in crate::hir_builder) fn flatten_inherited_layout(
    base_layout: &[FieldLayoutEntry],
    own_fields: Vec<HirField>,
    own_layout: Vec<FieldLayoutEntry>,
    inherited_span: Span,
) -> (Vec<HirField>, Vec<FieldLayoutEntry>) {
    let own_names: HashSet<&str> = own_layout.iter().map(|e| e.name.as_str()).collect();
    let mut fields = Vec::with_capacity(base_layout.len() + own_fields.len());
    for entry in base_layout {
        if own_names.contains(entry.name.as_str()) {
            continue;
        }
        fields.push(HirField {
            name: entry.name.clone(),
            ty: entry.ty.clone(),
            span: inherited_span,
            // An inherited field keeps the visibility it was declared
            // with on the base class.
            visibility: ast_visibility_to_hir(entry.visibility),
        });
    }
    fields.extend(own_fields);
    let layout = prepend_base_layout(base_layout, &own_layout);
    (fields, layout)
}
