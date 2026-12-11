//! The owned-object fields of a class that holds nothing else it must release.
//!
//! A tier decision that moves an object's owned children off the heap with it
//! must know every other field is inert: a string, an array or a `Shared<T>` the
//! object also owns would need the very destructor that move elides. This module
//! answers that for one definition, once, so the stack and arena passes read one
//! shape.

use axle_hir_core::ids::TypeId;

use crate::program::model::type_def::HirTypeDef;

/// One field that holds a non-nullable owned object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnedChild {
    /// The field's index in the class layout.
    pub index: u32,
    /// The class the field is declared to hold. A value stored there may be a
    /// subclass, which is why a reader that needs the exact class compares it.
    pub class: TypeId,
}

impl HirTypeDef {
    /// The non-nullable owned-object fields of a class, when every other field
    /// is a by-value primitive; `None` when any field holds something else a
    /// teardown would release (a string, an array, a handle, a nullable owner).
    ///
    /// An empty list is a class with only primitive fields — a container of
    /// nothing. A definition that is not a class-like shape answers `None`.
    pub fn owned_children_of_plain_owner(&self) -> Option<Vec<OwnedChild>> {
        let mut children = Vec::new();
        for (position, field) in self.class_fields()?.iter().enumerate() {
            if let Some(class) = field.ty.owned_object_class() {
                children.push(OwnedChild {
                    index: u32::try_from(position).ok()?,
                    class,
                });
            } else if !field.ty.is_value_primitive() {
                return None;
            }
        }
        Some(children)
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::program::HirField;

    const CHILD: TypeId = TypeId::new(3);

    fn class_with(field_types: Vec<HirType>) -> HirTypeDef {
        HirTypeDef::Class {
            name: "Owner".into(),
            base: None,
            traits: Vec::new(),
            fields: field_types
                .into_iter()
                .enumerate()
                .map(|(position, ty)| HirField {
                    name: format!("f{position}"),
                    ty,
                    span: Span::dummy(),
                    visibility: Visibility::Public,
                })
                .collect(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        }
    }

    fn owned_child() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(CHILD)))
    }

    #[test]
    fn test_owned_children_names_each_owned_field_beside_primitives() {
        let def = class_with(vec![owned_child(), HirType::I32, owned_child()]);
        assert_eq!(
            def.owned_children_of_plain_owner(),
            Some(vec![
                OwnedChild {
                    index: 0,
                    class: CHILD
                },
                OwnedChild {
                    index: 2,
                    class: CHILD
                },
            ])
        );
    }

    #[test]
    fn test_owned_children_refuses_a_class_holding_a_string() {
        let def = class_with(vec![owned_child(), HirType::String]);
        assert_eq!(def.owned_children_of_plain_owner(), None);
    }

    #[test]
    fn test_owned_children_refuses_a_nullable_owner() {
        let nullable = HirType::Nullable(Box::new(owned_child()));
        let def = class_with(vec![nullable]);
        assert_eq!(def.owned_children_of_plain_owner(), None);
    }

    #[test]
    fn test_owned_children_of_a_primitive_only_class_is_empty() {
        let def = class_with(vec![HirType::I64, HirType::Bool]);
        assert_eq!(def.owned_children_of_plain_owner(), Some(Vec::new()));
    }
}
