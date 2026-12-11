//! Inherited-field-layout flattening — the single composer that
//! prepends a base class's fields onto a derived class's own fields.
//!
//! Pipeline role: shared by stdlib-class synthesis
//! (`stdlib_class::synthesize`), the user-class lowerer
//! (`type_def::class`), and the order-independent layout pre-pass
//! (`pre_passes::preregister_field_layouts`).
//!
//! Entry: a base class's already-flattened layout plus the derived class's own
//! fields/layout. Exit: the flattened field list / layout with each field name
//! occupying exactly one slot.
//!
//! A name the derived class re-declares shadows the inherited slot, so
//! the inherited entry is dropped — keeping an inherited `message` at
//! the single stable offset the native `ExceptionPayload` ABI depends
//! on even when a subclass re-declares it.

use std::collections::HashSet;

use axle_diagnostics::Span;

use axle_hir::program::HirField;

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
/// immediate base's already-flattened `base_layout`.
///
/// Inherited fields have no source form in the derived declaration, so they are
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

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::TypeId;
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::ty::HirType;

    use axle_hir::program::HirField;

    use super::*;
    use crate::hir_builder::module_key::ModuleKey;

    const BASE_CLASS: u32 = 1;
    const OWN_CLASS: u32 = 2;

    fn entry(name: &str, declared_by: u32) -> FieldLayoutEntry {
        FieldLayoutEntry {
            name: name.to_string(),
            ty: HirType::I32,
            visibility: axle_ast::declaration::Visibility::Private,
            declared_in: ModuleKey::default(),
            declared_by: Some(TypeId::new(declared_by)),
            is_readonly: false,
            default: None,
        }
    }

    fn field(name: &str, span: Span) -> HirField {
        HirField {
            name: name.to_string(),
            ty: HirType::I32,
            span,
            visibility: Visibility::Public,
        }
    }

    /// The base entry a derived class re-declares is dropped, and the derived entry
    /// takes the tail. Keeping the base slot would give the name two offsets.
    #[test]
    fn test_prepend_base_layout_shadowed_name_is_dropped_and_the_own_entry_follows() {
        let base = [entry("a", BASE_CLASS), entry("b", BASE_CLASS)];
        let own = [entry("b", OWN_CLASS), entry("c", OWN_CLASS)];
        let layout = prepend_base_layout(&base, &own);
        let names: Vec<&str> = layout.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "c"]);
        assert_eq!(
            layout[1].declared_by,
            Some(TypeId::new(OWN_CLASS)),
            "the surviving `b` is the derived class's own field"
        );
    }

    /// An inherited field has no source form in the subclass, so it carries the
    /// subclass reference site as its span, while an own field keeps its own.
    #[test]
    fn test_flatten_inherited_layout_inherited_fields_carry_the_reference_span() {
        let inherited = Span::new(3, 9);
        let own_span = Span::new(20, 25);
        let base = [entry("a", BASE_CLASS)];
        let (fields, _) = flatten_inherited_layout(
            &base,
            vec![field("c", own_span)],
            vec![entry("c", OWN_CLASS)],
            inherited,
        );
        assert_eq!(fields[0].name, "a");
        assert_eq!(fields[0].span, inherited);
        assert_eq!(fields[1].span, own_span);
    }

    /// A shadowed inherited field leaves the flattened field list, so the name
    /// appears once, with the derived declaration's span.
    #[test]
    fn test_flatten_inherited_layout_drops_a_shadowed_field_from_the_list() {
        let own_span = Span::new(20, 25);
        let base = [entry("a", BASE_CLASS), entry("b", BASE_CLASS)];
        let (fields, layout) = flatten_inherited_layout(
            &base,
            vec![field("b", own_span)],
            vec![entry("b", OWN_CLASS)],
            Span::new(3, 9),
        );
        let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(fields[1].span, own_span);
        assert_eq!(layout.len(), 2);
    }
}
