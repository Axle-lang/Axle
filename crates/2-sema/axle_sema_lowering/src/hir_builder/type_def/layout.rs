//! Inherited-field-layout flattening — the single composer that
//! puts a derived class's fields after its base's.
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
//! The base's fields come first and in the base's own order, whatever the derived
//! class declares: a method of the base runs on a derived object and reads the
//! positions its own layout gave. A name the derived class re-declares therefore
//! takes the inherited slot over instead of adding one.

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;

use axle_hir::program::HirField;

use crate::hir_builder::ctx::FieldLayoutEntry;
use crate::hir_builder::type_def::ast_visibility_to_hir;

/// The already-flattened layout a derived class starts from.
#[derive(Clone, Copy)]
pub(in crate::hir_builder) struct BaseLayout<'a> {
    pub(in crate::hir_builder) class: TypeId,
    pub(in crate::hir_builder) slots: &'a [FieldLayoutEntry],
}

impl BaseLayout<'_> {
    /// The layout of the derived class declaring `own_layout`: every slot of the
    /// base at its position, then the fields the derived class adds.
    pub(in crate::hir_builder) fn extended_by(
        self,
        own_layout: &[FieldLayoutEntry],
    ) -> Vec<FieldLayoutEntry> {
        let own: HashMap<&str, &FieldLayoutEntry> =
            own_layout.iter().map(|e| (e.name.as_str(), e)).collect();
        let inherited_names: HashSet<&str> = self.slots.iter().map(|e| e.name.as_str()).collect();

        let inherited = self.slots.iter().map(|slot| FieldLayoutEntry {
            inherited_from: Some(slot.owner_in(self.class)),
            ..own.get(slot.name.as_str()).copied().unwrap_or(slot).clone()
        });
        let added = own_layout
            .iter()
            .filter(|e| !inherited_names.contains(e.name.as_str()));
        inherited.chain(added.cloned()).collect()
    }

    /// [`Self::extended_by`], with the field list in the same order.
    ///
    /// Inherited fields have no source form in the derived declaration, so they are
    /// attributed to `inherited_span` (the subclass reference site) rather
    /// than a `(0, 0)` sentinel.
    pub(in crate::hir_builder) fn flattened(
        self,
        own_fields: Vec<HirField>,
        own_layout: &[FieldLayoutEntry],
        inherited_span: Span,
    ) -> (Vec<HirField>, Vec<FieldLayoutEntry>) {
        let layout = self.extended_by(own_layout);
        let mut own: HashMap<String, HirField> = own_fields
            .into_iter()
            .map(|field| (field.name.clone(), field))
            .collect();
        let fields = layout
            .iter()
            .map(|slot| {
                own.remove(&slot.name).unwrap_or_else(|| HirField {
                    name: slot.name.clone(),
                    ty: slot.ty.clone(),
                    span: inherited_span,
                    // An inherited field keeps the visibility it was declared
                    // with on the base class.
                    visibility: ast_visibility_to_hir(slot.visibility),
                })
            })
            .collect();
        (fields, layout)
    }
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
            inherited_from: None,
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

    fn base(slots: &[FieldLayoutEntry]) -> BaseLayout<'_> {
        BaseLayout {
            class: TypeId::new(BASE_CLASS),
            slots,
        }
    }

    /// A re-declared name keeps the position the base's own methods read, with the
    /// derived declaration's facts, and the added field follows.
    #[test]
    fn test_extended_by_redeclared_name_keeps_the_inherited_position() {
        let slots = [entry("a", BASE_CLASS), entry("b", BASE_CLASS)];
        let own = [entry("c", OWN_CLASS), entry("a", OWN_CLASS)];
        let layout = base(&slots).extended_by(&own);
        let names: Vec<&str> = layout.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "c"]);
        assert_eq!(
            layout[0].declared_by,
            Some(TypeId::new(OWN_CLASS)),
            "the derived class declares the `a` it re-declared"
        );
    }

    /// One slot has one owner: the class that placed it, through any number of
    /// subclasses and across a re-declaration.
    #[test]
    fn test_extended_by_names_the_class_that_placed_each_slot() {
        const LEAF_CLASS: u32 = 3;
        let slots = [entry("a", BASE_CLASS)];
        let middle = base(&slots).extended_by(&[entry("b", OWN_CLASS)]);
        let leaf = BaseLayout {
            class: TypeId::new(OWN_CLASS),
            slots: &middle,
        }
        .extended_by(&[entry("b", LEAF_CLASS), entry("c", LEAF_CLASS)]);
        let owners: Vec<TypeId> = leaf
            .iter()
            .map(|slot| slot.owner_in(TypeId::new(LEAF_CLASS)))
            .collect();
        assert_eq!(owners, [BASE_CLASS, OWN_CLASS, LEAF_CLASS].map(TypeId::new));
    }

    /// An inherited field has no source form in the subclass, so it carries the
    /// subclass reference site as its span, while an own field keeps its own.
    #[test]
    fn test_flattened_inherited_fields_carry_the_reference_span() {
        let inherited = Span::new(3, 9);
        let own_span = Span::new(20, 25);
        let slots = [entry("a", BASE_CLASS)];
        let (fields, _) = base(&slots).flattened(
            vec![field("c", own_span)],
            &[entry("c", OWN_CLASS)],
            inherited,
        );
        assert_eq!(fields[0].name, "a");
        assert_eq!(fields[0].span, inherited);
        assert_eq!(fields[1].span, own_span);
    }

    /// The name appears once, with the derived declaration's span.
    #[test]
    fn test_flattened_lists_a_redeclared_field_once_with_its_own_span() {
        let own_span = Span::new(20, 25);
        let slots = [entry("a", BASE_CLASS), entry("b", BASE_CLASS)];
        let (fields, layout) = base(&slots).flattened(
            vec![field("b", own_span)],
            &[entry("b", OWN_CLASS)],
            Span::new(3, 9),
        );
        let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(fields[1].span, own_span);
        assert_eq!(layout.len(), 2);
    }
}
